use super::{WatcherSyncState, recover_returned_devices, stop_media_sync, sync_state_to_engine};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{ComputerUseControlState, ThreadId};
use serde_json::Value;
use tokio::sync::{Notify, watch};

use super::{HostPhoneAccessPolicy, spawn_device_event_watcher};
use crate::device::test_support::{FakeDeviceHost, FakeHubDevice};
use crate::device::{DeviceConfigureInput, DeviceIdleConfig, DeviceService, PhysicalIosFactory};
use crate::screen::phone_port::{
    Goat2PhoneEngine, PhoneAccessDecision, PhoneAccessPolicy, PhoneCallCtx, PhoneEngine,
    PhoneError, PhoneMethod, PhoneReadiness, PhoneReply,
};
use goat2_host_device::physical_ios::{
    DeviceClass, ForegroundState, InstalledAppInfo, ObserveOptions, ObserveResult, Orientation,
    PairWifiResult, PhysicalDeviceInfo, PhysicalInputCommand, PhysicalIosBackend, PhysicalIosError,
    PhysicalIosService, SidecarWsEndpoint, SpringBoardIconState, TransportKind, WaitAuthOptions,
    WaitAuthResult, WaitStableOptions, WaitStableResult,
};

const PHYS_UDID: &str = "00008110-0011223344556677";

struct StubPhysicalIosBackend;

#[async_trait]
impl PhysicalIosBackend for StubPhysicalIosBackend {
    async fn list_devices(&self) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError> {
        Ok(vec![PhysicalDeviceInfo {
            udid: PHYS_UDID.to_owned(),
            name: "Test Physical iPhone".to_owned(),
            product_type: "iPhone16,1".to_owned(),
            device_class: DeviceClass::Iphone,
            ios_version: "27.0".to_owned(),
            transport: TransportKind::Usb,
            paired_wifi: false,
            locked: Some(false),
            developer_mode: None,
            paused: false,
            allow_control: false,
            orientation: Orientation::Portrait,
            scale_factor: 3.0,
            scale_factor_estimated: false,
            host_id: None,
            wifi_host: None,
        }])
    }

    async fn foreground_state(&self, _udid: &str) -> Result<ForegroundState, PhysicalIosError> {
        Ok(ForegroundState {
            bundle_id: Some("com.apple.springboard".into()),
            locked: false,
            incoming_call_detected: false,
            top_banner_detected: false,
            observed_bundle_ids: vec![],
        })
    }

    async fn screenshot_png(&self, _udid: &str) -> Result<Vec<u8>, PhysicalIosError> {
        Ok(Vec::new())
    }

    async fn observe(
        &self,
        _udid: &str,
        _options: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError> {
        Err(PhysicalIosError::NotFound)
    }

    async fn wait_stable(
        &self,
        _udid: &str,
        _options: WaitStableOptions,
    ) -> Result<WaitStableResult, PhysicalIosError> {
        Err(PhysicalIosError::NotFound)
    }

    async fn wait_auth(
        &self,
        _udid: &str,
        _options: WaitAuthOptions,
    ) -> Result<WaitAuthResult, PhysicalIosError> {
        Err(PhysicalIosError::NotFound)
    }

    async fn pair_wifi(
        &self,
        udid: &str,
        _wifi_host: Option<&str>,
    ) -> Result<PairWifiResult, PhysicalIosError> {
        Ok(PairWifiResult {
            udid: udid.to_owned(),
            paired: false,
            address: None,
        })
    }

    async fn list_apps(&self, _udid: &str) -> Result<Vec<InstalledAppInfo>, PhysicalIosError> {
        Ok(Vec::new())
    }

    async fn springboard_icons(
        &self,
        _udid: &str,
    ) -> Result<SpringBoardIconState, PhysicalIosError> {
        Err(PhysicalIosError::NotFound)
    }

    async fn send_input(
        &self,
        _udid: &str,
        _command: PhysicalInputCommand,
        _control_epoch: u64,
        _orientation: Orientation,
    ) -> Result<(), PhysicalIosError> {
        Ok(())
    }

    async fn launch_app(
        &self,
        _udid: &str,
        _bundle_id: &str,
        _control_epoch: u64,
    ) -> Result<(), PhysicalIosError> {
        Ok(())
    }

    async fn revoke_control(&self, _udid: &str, _epoch: u64) -> Result<(), PhysicalIosError> {
        Ok(())
    }

    async fn ax_elements(&self, _udid: &str) -> Result<Value, PhysicalIosError> {
        Ok(serde_json::json!([]))
    }

    async fn release_hid(&self, _udid: &str) -> Result<(), PhysicalIosError> {
        Ok(())
    }

    async fn stop_media_stream(
        &self,
        _udid: &str,
        _stop_all: bool,
    ) -> Result<(), PhysicalIosError> {
        Ok(())
    }

    async fn close_tunnel(&self, _udid: &str) -> Result<(), PhysicalIosError> {
        Ok(())
    }

    async fn stop_sidecar(&self) -> Result<(), PhysicalIosError> {
        Ok(())
    }

    async fn stream_ws_endpoint(&self, _udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        Err(PhysicalIosError::NotFound)
    }

    async fn input_ws_endpoint(&self, _udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        Err(PhysicalIosError::NotFound)
    }

    async fn set_keep_awake(&self, _udid: &str, _enabled: bool) -> Result<bool, PhysicalIosError> {
        Ok(false)
    }
}

struct SpyPhoneEngine {
    inner: Goat2PhoneEngine,
    estop_calls: AtomicUsize,
    last_estop_report: Mutex<Option<Value>>,
    estop_notify: Notify,
    paused_devices: Mutex<Vec<String>>,
    pause_notify: Notify,
    resumed_devices: Mutex<Vec<String>>,
    resume_notify: Notify,
    resume_all_calls: AtomicUsize,
    resume_all_notify: Notify,
    revoked_devices: Mutex<Vec<String>>,
    revoke_notify: Notify,
    released_threads: Mutex<Vec<(String, String)>>,
    /// Paused, but by no person.
    left_paused: Mutex<Vec<String>>,
}

impl SpyPhoneEngine {
    fn new() -> Self {
        Self {
            inner: Goat2PhoneEngine::new_default(),
            estop_calls: AtomicUsize::new(0),
            last_estop_report: Mutex::new(None),
            estop_notify: Notify::new(),
            paused_devices: Mutex::new(Vec::new()),
            pause_notify: Notify::new(),
            resumed_devices: Mutex::new(Vec::new()),
            resume_notify: Notify::new(),
            resume_all_calls: AtomicUsize::new(0),
            resume_all_notify: Notify::new(),
            revoked_devices: Mutex::new(Vec::new()),
            revoke_notify: Notify::new(),
            released_threads: Mutex::new(Vec::new()),
            left_paused: Mutex::new(Vec::new()),
        }
    }

    async fn wait_resumed_contains(&self, device_id: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let notified = self.resume_notify.notified();
            if self
                .resumed_devices
                .lock()
                .unwrap()
                .iter()
                .any(|d| d == device_id)
            {
                return;
            }
            tokio::time::timeout_at(deadline, notified)
                .await
                .expect("timed out waiting for resume_device propagation");
        }
    }

    async fn wait_resume_all_at_least(&self, min: usize) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let notified = self.resume_all_notify.notified();
            if self.resume_all_calls.load(Ordering::SeqCst) >= min {
                return;
            }
            tokio::time::timeout_at(deadline, notified)
                .await
                .expect("timed out waiting for resume_all propagation");
        }
    }

    async fn wait_estop_at_least(&self, min: usize) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let notified = self.estop_notify.notified();
            if self.estop_calls.load(Ordering::SeqCst) >= min {
                return;
            }
            tokio::time::timeout_at(deadline, notified)
                .await
                .expect("timed out waiting for emergency_stop_all propagation");
        }
    }

    async fn wait_paused_contains(&self, device_id: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let notified = self.pause_notify.notified();
            if self
                .paused_devices
                .lock()
                .unwrap()
                .iter()
                .any(|d| d == device_id)
            {
                return;
            }
            tokio::time::timeout_at(deadline, notified)
                .await
                .expect("timed out waiting for pause_device propagation");
        }
    }

    async fn wait_revoked_contains(&self, device_id: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let notified = self.revoke_notify.notified();
            if self
                .revoked_devices
                .lock()
                .unwrap()
                .iter()
                .any(|d| d == device_id)
            {
                return;
            }
            tokio::time::timeout_at(deadline, notified)
                .await
                .expect("timed out waiting for revoke_device_control propagation");
        }
    }
}

#[async_trait]
impl PhoneEngine for SpyPhoneEngine {
    async fn readiness(&self, thread: &ThreadId) -> PhoneReadiness {
        self.inner.readiness(thread).await
    }

    async fn call(
        &self,
        ctx: PhoneCallCtx,
        method: PhoneMethod,
        args: Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.inner.call(ctx, method, args).await
    }

    async fn emergency_stop_all(&self) -> Value {
        let report = self.inner.emergency_stop_all().await;
        *self.last_estop_report.lock().unwrap() = Some(report.clone());
        self.estop_calls.fetch_add(1, Ordering::SeqCst);
        self.estop_notify.notify_waiters();
        report
    }

    fn attach_access_policy(&self, policy: Arc<dyn PhoneAccessPolicy>) {
        self.inner.attach_access_policy(policy);
    }

    fn attach_state_change_notifier(&self, notifier: Arc<dyn Fn() + Send + Sync>) {
        self.inner.attach_state_change_notifier(notifier);
    }

    async fn pause_device(&self, device_id: &str) {
        self.inner.pause_device(device_id).await;
        self.paused_devices
            .lock()
            .unwrap()
            .push(device_id.to_owned());
        self.pause_notify.notify_waiters();
    }

    async fn resume_device(&self, device_id: &str) {
        self.inner.resume_device(device_id).await;
        self.resumed_devices
            .lock()
            .unwrap()
            .push(device_id.to_owned());
        self.resume_notify.notify_waiters();
    }

    async fn resume_all(&self) -> Value {
        let report = self.inner.resume_all().await;
        self.resume_all_calls.fetch_add(1, Ordering::SeqCst);
        self.resume_all_notify.notify_waiters();
        report
    }

    fn is_emergency_stopped(&self) -> bool {
        self.inner.is_emergency_stopped()
    }

    fn is_device_stopped(&self, device_id: &str) -> bool {
        self.inner.is_device_stopped(device_id)
            || self
                .left_paused
                .lock()
                .unwrap()
                .iter()
                .any(|id| id == device_id)
    }

    async fn recover_transition_pause(&self, device_id: &str, _may_start: bool) -> bool {
        let mut left = self.left_paused.lock().unwrap();
        let before = left.len();
        left.retain(|id| id != device_id);
        left.len() < before
    }

    async fn revoke_device_control(&self, device_id: &str) {
        self.inner.revoke_device_control(device_id).await;
        self.revoked_devices
            .lock()
            .unwrap()
            .push(device_id.to_owned());
        self.revoke_notify.notify_waiters();
    }

    async fn release_thread_control(&self, device_id: &str, thread_id: &str) {
        self.inner
            .release_thread_control(device_id, thread_id)
            .await;
        self.released_threads
            .lock()
            .unwrap()
            .push((device_id.to_owned(), thread_id.to_owned()));
    }
}

fn configure_input(
    enabled: Option<bool>,
    agent_access_enabled: Option<bool>,
    project_agent_access: Option<BTreeMap<String, Option<bool>>>,
) -> DeviceConfigureInput {
    DeviceConfigureInput {
        enabled,
        agent_access_enabled,
        project_agent_access,
        ..Default::default()
    }
}

#[tokio::test]
async fn host_phone_access_policy_enforces_device_support_project_access_and_physical_controls() {
    let tmp = tempfile::tempdir().unwrap();
    // A person's per-phone grant is the subject: start without the USB default (plan 2026-12-09 S12).
    crate::device::test_support::usb_control_default_off(tmp.path());
    let phys_service = Arc::new(PhysicalIosService::new(Arc::new(StubPhysicalIosBackend)));
    let factory: PhysicalIosFactory = {
        let phys = Arc::clone(&phys_service);
        Arc::new(move || Ok(Arc::clone(&phys)))
    };
    let fake_host = FakeDeviceHost::new(vec![FakeHubDevice::ios("sim-01", "iPhone Sim").booted()]);
    let devices = DeviceService::with_host_and_physical_ios(
        tmp.path().to_path_buf(),
        "test-token".into(),
        fake_host,
        DeviceIdleConfig::default(),
        factory,
    );
    let (cua_tx, cua_rx) = watch::channel(ComputerUseControlState::default());
    let policy = HostPhoneAccessPolicy::new(
        Arc::clone(&devices),
        cua_rx,
        Arc::new(|thread: &ThreadId| match thread.as_str() {
            "thr-denied-proj" => Some("proj-denied".into()),
            "thr-allowed-proj" => Some("proj-allowed".into()),
            _ => None,
        }),
    );

    let t_denied = ThreadId::new("thr-denied-proj");
    let t_allowed = ThreadId::new("thr-allowed-proj");

    // 1. A fresh DeviceService is ready out of the box; a person's opt-out -> device_support_disabled.
    assert_eq!(
        policy.check_readiness(&t_allowed).await,
        PhoneReadiness::Ready
    );
    devices
        .configure(configure_input(Some(false), Some(false), None))
        .await
        .unwrap();
    match policy.check_readiness(&t_allowed).await {
        PhoneReadiness::NotReady { code, .. } => assert_eq!(code, "device_support_disabled"),
        other => panic!("expected device_support_disabled, got {other:?}"),
    }

    // 2. Enable device support, keep agent_access_enabled = false -> device_agent_access_disabled.
    devices
        .configure(configure_input(Some(true), Some(false), None))
        .await
        .unwrap();
    match policy.check_readiness(&t_allowed).await {
        PhoneReadiness::NotReady { code, .. } => assert_eq!(code, "device_agent_access_disabled"),
        other => panic!("expected device_agent_access_disabled, got {other:?}"),
    }

    // 3. Enable global agent access, override proj-denied = false.
    let overrides = BTreeMap::from([("proj-denied".to_owned(), Some(false))]);
    devices
        .configure(configure_input(Some(true), Some(true), Some(overrides)))
        .await
        .unwrap();
    match policy.check_readiness(&t_denied).await {
        PhoneReadiness::NotReady { code, .. } => assert_eq!(code, "device_agent_access_disabled"),
        other => panic!("expected per-project denial, got {other:?}"),
    }
    assert_eq!(
        policy.check_readiness(&t_allowed).await,
        PhoneReadiness::Ready
    );

    // 4. Unknown device is denied fail-closed (never bypasses approval) and names device.open.
    match policy.check_mutation(&t_allowed, "unknown-device-99").await {
        PhoneAccessDecision::Denied { code, next_step } => {
            assert_eq!(code, "device_control_unapproved");
            assert!(
                next_step.contains("device.open"),
                "device_control_unapproved nextStep should name device.open: {next_step}"
            );
        }
        other => panic!("expected device_control_unapproved, got {other:?}"),
    }

    // 5. Physical iOS device starts with allow_control = false -> control_disabled.
    devices.list(false, None).await.unwrap();
    match policy.check_mutation(&t_allowed, PHYS_UDID).await {
        PhoneAccessDecision::Denied { code, .. } => assert_eq!(code, "control_disabled"),
        other => panic!("expected control_disabled, got {other:?}"),
    }

    // 6. Operator enables control -> mutation allowed.
    phys_service
        .set_control_mode(PHYS_UDID, true)
        .await
        .unwrap();
    devices.list(false, None).await.unwrap();
    assert_eq!(
        policy.check_mutation(&t_allowed, PHYS_UDID).await,
        PhoneAccessDecision::Allowed
    );

    // 7. Operator pauses device -> device_paused.
    phys_service.pause(PHYS_UDID).await.unwrap();
    devices.list(false, None).await.unwrap();
    match policy.check_mutation(&t_allowed, PHYS_UDID).await {
        PhoneAccessDecision::Denied { code, .. } => assert_eq!(code, "device_paused"),
        other => panic!("expected device_paused, got {other:?}"),
    }

    // 8. Host emergency stop -> computer_use_emergency_stopped.
    cua_tx.send_replace(ComputerUseControlState {
        emergency_stopped: true,
        reason: Some("Esc".into()),
        stopped_at: Some(1),
    });
    match policy.check_readiness(&t_allowed).await {
        PhoneReadiness::NotReady { code, next_step } => {
            assert_eq!(code, "computer_use_emergency_stopped");
            // Phone Use never blames Computer Use or asks for it: the stop is the person's
            // host-wide stop, resumed from the stop banner, whatever the Computer Use setting.
            assert!(
                !next_step.to_ascii_lowercase().contains("computer use"),
                "{next_step}"
            );
            assert!(next_step.contains("emergency stop"), "{next_step}");
        }
        other => panic!("expected computer_use_emergency_stopped, got {other:?}"),
    }

    devices.shutdown_all().await;
}

/// Phone Use is on by default (owner 2026-12-08): with no saved config, simulators and emulators are ready for agents
/// at once, and so are physical iPhones and Android phones on USB (owner 2026-12-09, plan S12); a person can still
/// disable each one.
#[tokio::test]
async fn fresh_default_config_readies_virtual_devices_and_usb_physical_phones() {
    const SERIAL: &str = "R5CT1ABC";
    let tmp = tempfile::tempdir().unwrap();
    let phys_service = Arc::new(PhysicalIosService::new(Arc::new(StubPhysicalIosBackend)));
    let factory: PhysicalIosFactory = {
        let phys = Arc::clone(&phys_service);
        Arc::new(move || Ok(Arc::clone(&phys)))
    };
    let fake_host = FakeDeviceHost::with_android(vec![
        FakeHubDevice::ios("sim-01", "iPhone Sim").booted(),
        FakeHubDevice::android("emulator-5554", "goat-dev").booted(),
        FakeHubDevice::android(SERIAL, "Pixel 9")
            .booted()
            .physical(),
    ]);
    let devices = DeviceService::with_host_and_physical_ios(
        tmp.path().to_path_buf(),
        "test-token".into(),
        fake_host,
        DeviceIdleConfig::default(),
        factory,
    );
    // adb reads the phone's hardware serial; an automatic USB grant needs it (plan 2026-12-09 S12).
    devices.set_android_adb_probe_for_test(Arc::new(|serial: &str, read| {
        (read == goat2_host_device::AndroidRead::HardwareSerial && serial == SERIAL)
            .then(|| b"HW-1".to_vec())
    }));
    let (_cua_tx, cua_rx) = watch::channel(ComputerUseControlState::default());
    let policy = HostPhoneAccessPolicy::new(Arc::clone(&devices), cua_rx, Arc::new(|_| None));
    let thread = ThreadId::new("thr-fresh");
    let state = devices.state().await;
    assert!(state.agent_access_enabled);
    assert_eq!(
        state.host_status,
        crate::device::DeviceHostStatus::Idle,
        "device support is on but nothing starts before the first request"
    );

    assert_eq!(policy.check_readiness(&thread).await, PhoneReadiness::Ready);
    devices.list(false, None).await.unwrap();
    for device in ["sim-01", "emulator-5554", SERIAL, PHYS_UDID] {
        assert_eq!(
            policy.check_mutation(&thread, device).await,
            PhoneAccessDecision::Allowed,
            "{device}"
        );
    }
    match policy.check_mutation(&thread, "unknown-device-99").await {
        PhoneAccessDecision::Denied { code, .. } => assert_eq!(code, "device_control_unapproved"),
        other => panic!("expected device_control_unapproved, got {other:?}"),
    }

    devices.shutdown_all().await;
}

#[tokio::test]
async fn device_service_watcher_propagates_pause_control_disabled_disable_and_shutdown() {
    let tmp = tempfile::tempdir().unwrap();
    crate::device::test_support::usb_control_default_off(tmp.path());
    let phys_service = Arc::new(PhysicalIosService::new(Arc::new(StubPhysicalIosBackend)));
    let factory: PhysicalIosFactory = {
        let phys = Arc::clone(&phys_service);
        Arc::new(move || Ok(Arc::clone(&phys)))
    };
    let fake_host = FakeDeviceHost::new(vec![FakeHubDevice::ios("sim-01", "iPhone Sim").booted()]);
    let devices = DeviceService::with_host_and_physical_ios(
        tmp.path().to_path_buf(),
        "test-token".into(),
        fake_host,
        DeviceIdleConfig::default(),
        factory,
    );

    let spy = Arc::new(SpyPhoneEngine::new());
    let engine: Arc<dyn PhoneEngine> = spy.clone();
    let watcher = spawn_device_event_watcher(&devices, &engine).expect("tokio runtime active");

    // Enable device support & list physical device (starts with allow_control = false -> revoke_device_control).
    devices
        .configure(configure_input(Some(true), Some(true), None))
        .await
        .unwrap();
    devices.list(false, None).await.unwrap();
    spy.wait_revoked_contains(PHYS_UDID).await;

    // Pause physical device -> pause_device propagated.
    phys_service.pause(PHYS_UDID).await.unwrap();
    devices.list(false, None).await.unwrap();
    spy.wait_paused_contains(PHYS_UDID).await;

    // Disable device support -> emergency_stop_all propagated (privacy curtain active).
    devices
        .configure(configure_input(Some(false), None, None))
        .await
        .unwrap();
    spy.wait_estop_at_least(1).await;
    let estop_report = spy
        .last_estop_report
        .lock()
        .unwrap()
        .clone()
        .expect("estop report recorded");
    assert_eq!(
        estop_report["privacyCurtainActive"],
        serde_json::json!(true)
    );

    // Re-enable then shutdown_all -> another emergency_stop_all propagated via media revocation watch.
    let before_shutdown = spy.estop_calls.load(Ordering::SeqCst);
    devices
        .configure(configure_input(Some(true), Some(true), None))
        .await
        .unwrap();
    devices.shutdown_all().await;
    spy.wait_estop_at_least(before_shutdown + 1).await;

    drop(engine);
    drop(spy);
    watcher.abort();
}

#[tokio::test]
async fn sim14_watcher_bridge_propagates_resume_device_and_resume_all_on_reenable() {
    let tmp = tempfile::tempdir().unwrap();
    let phys_service = Arc::new(PhysicalIosService::new(Arc::new(StubPhysicalIosBackend)));
    let factory: PhysicalIosFactory = {
        let phys = Arc::clone(&phys_service);
        Arc::new(move || Ok(Arc::clone(&phys)))
    };
    let fake_host = FakeDeviceHost::new(vec![FakeHubDevice::ios("sim-01", "iPhone Sim").booted()]);
    let devices = DeviceService::with_host_and_physical_ios(
        tmp.path().to_path_buf(),
        "test-token".into(),
        fake_host,
        DeviceIdleConfig::default(),
        factory,
    );

    let spy = Arc::new(SpyPhoneEngine::new());
    let engine: Arc<dyn PhoneEngine> = spy.clone();
    let watcher = spawn_device_event_watcher(&devices, &engine).expect("tokio runtime active");

    devices
        .configure(configure_input(Some(true), Some(true), None))
        .await
        .unwrap();
    devices.list(false, None).await.unwrap();

    // Pause physical iPhone -> watcher pauses engine; resume -> watcher resumes engine.
    phys_service.pause(PHYS_UDID).await.unwrap();
    devices.list(false, None).await.unwrap();
    spy.wait_paused_contains(PHYS_UDID).await;

    phys_service.resume(PHYS_UDID).await.unwrap();
    devices.list(false, None).await.unwrap();
    spy.wait_resumed_contains(PHYS_UDID).await;

    // Emergency stop on PhoneEngine surfaces `paused == Some(true)` through DeviceService bridge.
    let _ = engine.emergency_stop_all().await;
    devices.notify_state_changed();
    let stopped_state = devices.state().await;
    assert!(
        stopped_state
            .devices
            .iter()
            .any(|d| d.id == "sim-01" && d.paused == Some(true)),
        "expected sim-01 paused via PhoneEngineBridge overlay: {:?}",
        stopped_state.devices
    );

    // Resuming all devices through DeviceService clears PhoneEngine stop and `paused` overlay.
    devices.resume_all_devices().await;
    assert!(!engine.is_emergency_stopped());
    let resumed_state = devices.state().await;
    assert!(
        resumed_state
            .devices
            .iter()
            .any(|d| d.id == "sim-01" && d.paused != Some(true)),
        "expected sim-01 unpaused after resume_all_devices: {:?}",
        resumed_state.devices
    );

    // Disable -> Re-enable device support calls resume_all on transition back to enabled.
    let before_resume_all = spy.resume_all_calls.load(Ordering::SeqCst);
    devices
        .configure(configure_input(Some(false), None, None))
        .await
        .unwrap();
    spy.wait_estop_at_least(1).await;
    devices
        .configure(configure_input(Some(true), Some(true), None))
        .await
        .unwrap();
    spy.wait_resume_all_at_least(before_resume_all + 1).await;

    devices.shutdown_all().await;
    drop(engine);
    drop(spy);
    watcher.abort();
}

#[tokio::test]
async fn host_phone_access_policy_gates_physical_android_on_operator_grant() {
    const SERIAL: &str = "R5CT1ABC";
    let tmp = tempfile::tempdir().unwrap();
    crate::device::test_support::usb_control_default_off(tmp.path());
    let fake_host = FakeDeviceHost::with_android(vec![
        FakeHubDevice::android(SERIAL, "Pixel 9")
            .booted()
            .physical(),
        FakeHubDevice::android("emulator-5554", "goat-dev").booted(),
    ]);
    let devices =
        DeviceService::with_host(tmp.path().to_path_buf(), "test-token".into(), fake_host);
    let (cua_tx, cua_rx) = watch::channel(ComputerUseControlState::default());
    let policy = HostPhoneAccessPolicy::new(
        Arc::clone(&devices),
        cua_rx,
        Arc::new(|thread: &ThreadId| match thread.as_str() {
            "thr-denied-proj" => Some("proj-denied".into()),
            _ => None,
        }),
    );
    let spy = Arc::new(SpyPhoneEngine::new());
    let engine: Arc<dyn PhoneEngine> = spy.clone();
    let watcher = spawn_device_event_watcher(&devices, &engine).expect("tokio runtime active");
    let thread = ThreadId::new("thr-android");
    let denied_thread = ThreadId::new("thr-denied-proj");
    let overrides = BTreeMap::from([("proj-denied".to_owned(), Some(false))]);
    devices
        .configure(configure_input(Some(true), Some(true), Some(overrides)))
        .await
        .unwrap();
    devices.list(false, None).await.unwrap();

    let expect_denied = |decision: PhoneAccessDecision, want: &str| match decision {
        PhoneAccessDecision::Denied { code, .. } => assert_eq!(code, want),
        other => panic!("expected {want}, got {other:?}"),
    };

    // A physical Android phone is read-only until the operator grants control; agents cannot
    // grant it themselves (the policy has no write path), so claimControl stays denied.
    expect_denied(
        policy.check_mutation(&thread, SERIAL).await,
        "control_disabled",
    );
    spy.wait_revoked_contains(SERIAL).await;
    // Emulators keep working without a grant.
    assert_eq!(
        policy.check_mutation(&thread, "emulator-5554").await,
        PhoneAccessDecision::Allowed
    );

    // Operator grant -> mutations allowed for permitted projects only.
    devices
        .set_physical_android_control(
            None,
            SERIAL,
            true,
            None,
            devices.android_control_generation(),
        )
        .await
        .unwrap();
    assert_eq!(
        policy.check_mutation(&thread, SERIAL).await,
        PhoneAccessDecision::Allowed
    );
    expect_denied(
        policy.check_mutation(&denied_thread, SERIAL).await,
        "device_agent_access_disabled",
    );

    // Emergency stop pauses the granted phone until the operator resumes it.
    devices.emergency_stop_physical_sessions().await;
    expect_denied(
        policy.check_mutation(&thread, SERIAL).await,
        "device_paused",
    );
    devices.resume_physical_android(None, SERIAL).await.unwrap();
    assert_eq!(
        policy.check_mutation(&thread, SERIAL).await,
        PhoneAccessDecision::Allowed
    );

    // Host-wide computer-use stop denies regardless of the grant.
    cua_tx.send_replace(ComputerUseControlState {
        emergency_stopped: true,
        reason: Some("Esc".into()),
        stopped_at: Some(1),
    });
    expect_denied(
        policy.check_mutation(&thread, SERIAL).await,
        "computer_use_emergency_stopped",
    );
    cua_tx.send_replace(ComputerUseControlState::default());

    // Revoke: the next mutation is denied and the engine drops its lease before the call returns.
    spy.revoked_devices.lock().unwrap().clear();
    devices
        .set_physical_android_control(
            None,
            SERIAL,
            false,
            None,
            devices.android_control_generation(),
        )
        .await
        .unwrap();
    assert!(
        spy.revoked_devices
            .lock()
            .unwrap()
            .iter()
            .any(|d| d == SERIAL),
        "revoke must reach the phone engine before the operator call returns"
    );
    expect_denied(
        policy.check_mutation(&thread, SERIAL).await,
        "control_disabled",
    );

    // Device support off denies everything; re-enabling starts the phone read-only again.
    devices
        .set_physical_android_control(
            None,
            SERIAL,
            true,
            None,
            devices.android_control_generation(),
        )
        .await
        .unwrap();
    devices
        .configure(configure_input(Some(false), None, None))
        .await
        .unwrap();
    expect_denied(
        policy.check_mutation(&thread, SERIAL).await,
        "device_support_disabled",
    );
    devices
        .configure(configure_input(Some(true), Some(true), None))
        .await
        .unwrap();
    devices.list(false, None).await.unwrap();
    expect_denied(
        policy.check_mutation(&thread, SERIAL).await,
        "control_disabled",
    );

    devices.shutdown_all().await;
    drop(engine);
    drop(spy);
    watcher.abort();
}

/// #6618: an engine-originated stop/pause (not initiated by DeviceService) must push an SSE
/// update with `paused: Some(true)` so DeviceWorkspace draws the Paused bar and Resume button,
/// and operator Resume from Devices must clear both engine and UI state.
#[tokio::test]
async fn engine_originated_stop_notifies_device_service_sse_and_is_resumable_from_devices_panel() {
    const EMU: &str = "emulator-5554";
    let tmp = tempfile::tempdir().unwrap();
    let phys_service = Arc::new(PhysicalIosService::new(Arc::new(StubPhysicalIosBackend)));
    let factory: PhysicalIosFactory = {
        let phys = Arc::clone(&phys_service);
        Arc::new(move || Ok(Arc::clone(&phys)))
    };
    let fake_host =
        FakeDeviceHost::with_android(vec![FakeHubDevice::android(EMU, "goat-dev").booted()]);
    let devices = DeviceService::with_host_and_physical_ios(
        tmp.path().to_path_buf(),
        "test-token".into(),
        fake_host,
        DeviceIdleConfig::default(),
        factory,
    );
    let (_cua_tx, cua_rx) = watch::channel(ComputerUseControlState::default());
    let policy = Arc::new(HostPhoneAccessPolicy::new(
        Arc::clone(&devices),
        cua_rx,
        Arc::new(|_| None),
    ));

    let spy = Arc::new(SpyPhoneEngine::new());
    let engine: Arc<dyn PhoneEngine> = Arc::clone(&spy) as Arc<dyn PhoneEngine>;
    engine.attach_access_policy(Arc::clone(&policy) as Arc<dyn PhoneAccessPolicy>);
    let watcher = spawn_device_event_watcher(&devices, &engine).expect("watcher spawned");
    devices.list(false, None).await.unwrap();

    let mut sse_rx = devices.subscribe();
    let thread = ThreadId::new("thr-6618-sse");

    // Trigger stop directly on the phone engine (DeviceService did not originate this stop).
    let _ = engine.emergency_stop_all().await;

    // DeviceService::state() must immediately overlay paused = Some(true).
    let state = devices.state().await;
    assert_eq!(
        state.devices.iter().find(|d| d.id == EMU).unwrap().paused,
        Some(true),
        "engine stop must overlay paused: true in DeviceService state"
    );

    // SSE subscribers (DeviceWorkspace) must receive paused: true without an unrelated refresh.
    let sse_state = tokio::time::timeout(Duration::from_secs(2), sse_rx.recv())
        .await
        .expect("engine stop must trigger SSE notification to DeviceWorkspace")
        .expect("SSE channel open");
    assert_eq!(
        sse_state
            .devices
            .iter()
            .find(|d| d.id == EMU)
            .unwrap()
            .paused,
        Some(true)
    );

    // Mutation policy must refuse with device_paused.
    match policy.check_mutation(&thread, EMU).await {
        PhoneAccessDecision::Denied { code, .. } => assert_eq!(code, "device_paused"),
        other => panic!("expected device_paused, got {other:?}"),
    }

    // Operator clicks Resume in Devices panel -> clears engine stop and UI paused bar.
    let resumed = devices.resume_device(None, EMU).await.unwrap();
    assert_eq!(
        resumed.devices.iter().find(|d| d.id == EMU).unwrap().paused,
        None
    );
    assert!(!engine.is_device_stopped(EMU));
    assert_eq!(
        policy.check_mutation(&thread, EMU).await,
        PhoneAccessDecision::Allowed
    );

    devices.shutdown_all().await;
    drop(engine);
    drop(spy);
    watcher.abort();
}

#[tokio::test]
async fn device_close_releases_thread_control_and_policy_tracks_open_sessions_for_reclaim() {
    let tmp = tempfile::tempdir().unwrap();
    let phys_service = Arc::new(PhysicalIosService::new(Arc::new(StubPhysicalIosBackend)));
    let factory: PhysicalIosFactory = {
        let phys = Arc::clone(&phys_service);
        Arc::new(move || Ok(Arc::clone(&phys)))
    };
    let fake_host = FakeDeviceHost::new(vec![FakeHubDevice::ios("sim-01", "iPhone Sim").booted()]);
    let devices = DeviceService::with_host_and_physical_ios(
        tmp.path().to_path_buf(),
        "test-token".into(),
        fake_host,
        DeviceIdleConfig::default(),
        factory,
    );
    let (_cua_tx, cua_rx) = watch::channel(ComputerUseControlState::default());
    let policy = HostPhoneAccessPolicy::new(Arc::clone(&devices), cua_rx, Arc::new(|_| None));
    let spy = Arc::new(SpyPhoneEngine::new());
    let engine: Arc<dyn PhoneEngine> = spy.clone();
    let watcher = spawn_device_event_watcher(&devices, &engine).expect("watcher spawned");

    devices.list(false, None).await.unwrap();
    let t1 = ThreadId::new("thr-open-1");
    let t2 = ThreadId::new("thr-closed-2");

    assert!(!policy.has_open_session(&t1, PHYS_UDID).await);

    devices
        .open(crate::device::DeviceOpenInput {
            host_id: None,
            thread_id: t1.as_str().to_owned(),
            device_id: PHYS_UDID.to_owned(),
            platform: crate::device::DevicePlatform::Ios,
            boot: Some(false),
        })
        .await
        .unwrap();
    assert!(policy.has_open_session(&t1, PHYS_UDID).await);
    assert!(
        !policy
            .can_reclaim_stale_lease(PHYS_UDID, "screen-cell:thr-open-1")
            .await
    );
    assert!(
        policy
            .can_reclaim_stale_lease(PHYS_UDID, "screen-cell:thr-closed-2")
            .await
    );
    assert!(!policy.has_open_session(&t2, PHYS_UDID).await);

    devices
        .close(crate::device::DeviceCloseInput {
            host_id: None,
            thread_id: t1.as_str().to_owned(),
            device_id: Some(PHYS_UDID.to_owned()),
            shutdown: Some(false),
        })
        .await
        .unwrap();
    assert!(!policy.has_open_session(&t1, PHYS_UDID).await);
    assert!(
        spy.released_threads
            .lock()
            .unwrap()
            .contains(&(PHYS_UDID.to_owned(), t1.as_str().to_owned())),
        "device.close must automatically release the thread's control lease"
    );

    devices.shutdown_all().await;
    drop(engine);
    drop(spy);
    watcher.abort();
}

/// A phone that re-enumerated on USB is missing from the host's list until something lists again. The bind that finds
/// it has the host do so, or the phone would refuse control.
#[tokio::test]
async fn a_phone_back_from_a_usb_flicker_is_listed_again() {
    const PHONE: &str = "R3CT00FAKE";
    let phone = || {
        FakeHubDevice::android(PHONE, "SM-F936N")
            .booted()
            .physical()
    };
    let tmp = tempfile::tempdir().unwrap();
    let fake = FakeDeviceHost::with_android(vec![phone()]);
    let devices = DeviceService::with_host(tmp.path().to_path_buf(), "tok".into(), fake.clone());
    crate::device::test_support::enable_device_support(&devices, true).await;
    let (_tx, rx) = watch::channel(ComputerUseControlState::default());
    let policy = HostPhoneAccessPolicy::new(devices.clone(), rx, Arc::new(|_| None));
    let thread = ThreadId::new("t-usb");
    // The fake phone has no hardware serial to grant control by; that half is tested in goat2-host-device
    // (physical_control_tests). Here "unapproved" means the host does not list the phone.
    let unlisted = |decision| {
        matches!(
            decision,
            PhoneAccessDecision::Denied {
                code: "device_control_unapproved",
                ..
            }
        )
    };
    assert!(!unlisted(policy.check_mutation(&thread, PHONE).await));

    assert!(fake.hub().remove_device(PHONE));
    devices.list(false, None).await.unwrap();
    assert!(unlisted(policy.check_mutation(&thread, PHONE).await));
    assert!(policy.expects_android_phone(PHONE).await);
    assert!(!policy.expects_android_phone("NOPE1").await);

    fake.hub().add_device(phone());
    policy.ensure_android_phone_listed(PHONE).await;
    assert!(!unlisted(policy.check_mutation(&thread, PHONE).await));

    // A listed phone, or one the host never saw, costs no listing.
    let reads = fake.android().adb_reads();
    policy.ensure_android_phone_listed(PHONE).await;
    policy.ensure_android_phone_listed("NOPE1").await;
    assert_eq!(fake.android().adb_reads(), reads);
}

/// Turning device support off is announced twice, by the media watch and by the device list, and the
/// watcher may hear of the first one last. When device support is on again by then, a stop would
/// have nothing left to end it (#7070).
#[tokio::test]
async fn a_late_media_stop_never_leaves_phones_stopped() {
    let tmp = tempfile::tempdir().unwrap();
    let fake_host = FakeDeviceHost::with_android(vec![
        FakeHubDevice::android("emulator-5554", "goat-dev").booted(),
    ]);
    let devices =
        DeviceService::with_host(tmp.path().to_path_buf(), "test-token".into(), fake_host);
    let engine: Arc<dyn PhoneEngine> = Arc::new(SpyPhoneEngine::new());
    let mut prev = WatcherSyncState::default();
    let set = |on| configure_input(Some(on), Some(true), None);

    devices.configure(set(true)).await.unwrap();
    let on = devices.state().await;
    devices.configure(set(false)).await.unwrap();
    let off = devices.state().await;

    // Heard first: the media stop. An older device list does not end it while support is off.
    stop_media_sync(&engine, &devices, &mut prev).await;
    assert!(engine.is_emergency_stopped());
    sync_state_to_engine(&engine, &on, devices.is_enabled_and_active(), &mut prev).await;
    sync_state_to_engine(&engine, &off, devices.is_enabled_and_active(), &mut prev).await;
    assert!(engine.is_emergency_stopped());

    // On again, and only now the media stop of the next off arrives.
    devices.configure(set(true)).await.unwrap();
    sync_state_to_engine(&engine, &on, devices.is_enabled_and_active(), &mut prev).await;
    assert!(!engine.is_emergency_stopped());
    stop_media_sync(&engine, &devices, &mut prev).await;
    assert!(!engine.is_emergency_stopped());

    // A host that shuts down stops the phones and never resumes them.
    devices.shutdown_all().await;
    stop_media_sync(&engine, &devices, &mut prev).await;
    sync_state_to_engine(&engine, &on, devices.is_enabled_and_active(), &mut prev).await;
    assert!(engine.is_emergency_stopped());
}

/// An emulator or simulator that stopped and runs again is not left paused. A person's pause in the
/// panel stays, and so does the pause of a physical phone (#7070).
#[tokio::test]
async fn a_virtual_device_that_comes_back_is_not_left_paused() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = || {
        vec![
            FakeHubDevice::android("emulator-5554", "goat-dev").booted(),
            FakeHubDevice::ios("sim-01", "iPhone Sim").booted(),
            FakeHubDevice::android("R5CTPHONE", "usb")
                .booted()
                .physical(),
        ]
    };
    let devices = DeviceService::with_host(
        tmp.path().to_path_buf(),
        "test-token".into(),
        FakeDeviceHost::with_android(fake()),
    );
    let spy = Arc::new(SpyPhoneEngine::new());
    let engine: Arc<dyn PhoneEngine> = spy.clone();
    devices
        .configure(configure_input(Some(true), Some(true), None))
        .await
        .unwrap();
    devices.attach_phone_bridge(Arc::new(super::DevicePhoneBridge {
        engine: Arc::downgrade(&engine),
    }));
    let on = devices.list(false, None).await.unwrap();
    let ids: Vec<String> = on.devices.iter().map(|d| d.id.clone()).collect();
    assert!(ids.iter().any(|id| id == "emulator-5554"), "{ids:?}");
    assert!(ids.iter().any(|id| id == "sim-01"), "{ids:?}");
    let mut off = on.clone();
    for device in &mut off.devices {
        device.booted = false;
    }
    let left = || spy.left_paused.lock().unwrap().clone();
    let mut prev = WatcherSyncState::default();

    recover_returned_devices(&engine, &devices, &on, &mut prev).await;
    *spy.left_paused.lock().unwrap() = ids.clone();
    // Still running: nothing says that it works again.
    recover_returned_devices(&engine, &devices, &on, &mut prev).await;
    assert_eq!(left(), ids);
    recover_returned_devices(&engine, &devices, &off, &mut prev).await;
    assert_eq!(left(), ids);
    recover_returned_devices(&engine, &devices, &on, &mut prev).await;
    assert_eq!(left(), ["R5CTPHONE"]);

    // Paused by a person in the panel.
    devices.pause_device(None, "emulator-5554").await.unwrap();
    devices.pause_device(None, "sim-01").await.unwrap();
    *spy.left_paused.lock().unwrap() = ids.clone();
    recover_returned_devices(&engine, &devices, &off, &mut prev).await;
    recover_returned_devices(&engine, &devices, &on, &mut prev).await;
    assert_eq!(left(), ids);
    for id in ["emulator-5554", "sim-01"] {
        assert_eq!(devices.pause_source("local", id), Some("operator"));
        assert!(!devices.recover_transition_pause("local", id, true).await);
    }
}
