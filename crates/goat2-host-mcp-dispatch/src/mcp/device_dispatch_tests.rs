//! Unit tests for `crate::mcp::device_dispatch`.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use goat2_contracts::{RunId, ThreadId, ThreadKind};
use serde_json::json;

use crate::device::{
    DEVICE_HUB_ROUTE_PREFIX, DeviceHostKind, DeviceHostStatusEntry, DeviceSession, DeviceSummary,
    LOCAL_DEVICE_HOST_LABEL,
};

use super::*;

fn test_caller(thread: &str) -> Caller {
    Caller {
        thread_id: ThreadId::new(thread),
        run_id: RunId::new("run-1"),
        process_generation: 1,
        kind: ThreadKind::User,
    }
}

fn sample_device(id: &str, host_id: &str, platform: DevicePlatform, booted: bool) -> DeviceSummary {
    DeviceSummary {
        host_id: host_id.to_owned(),
        id: id.to_owned(),
        platform,
        name: format!("Sim {id}"),
        version: "18.0".to_owned(),
        booted,
        physical: false,
        transport: None,
        paused: None,
        allow_control: None,
        locked: None,
        wait_auth: None,
    }
}

fn sample_session(thread_id: &str, host_id: &str, device_id: &str) -> DeviceSession {
    DeviceSession {
        thread_id: thread_id.to_owned(),
        host_id: host_id.to_owned(),
        device_id: device_id.to_owned(),
        platform: DevicePlatform::Ios,
        opened_at: "2026-12-03T00:00:00Z".to_owned(),
    }
}

fn sample_state(devices: Vec<DeviceSummary>, sessions: Vec<DeviceSession>) -> DeviceServiceState {
    DeviceServiceState {
        supports_host_retry: Some(true),
        supports_tool_update: Some(true),
        supports_tool_inspection: Some(true),
        supports_eas_hosts: Some(false),
        hosts: vec![DeviceHostSummary {
            id: LOCAL_DEVICE_HOST_ID.to_owned(),
            kind: DeviceHostKind::Local,
            label: LOCAL_DEVICE_HOST_LABEL.to_owned(),
            platforms: Vec::new(),
            tools: None,
            tool_inspection_error: None,
            hub_installed: true,
            agent_device_installed: false,
        }],
        host_status: DeviceHostStatus::Ready,
        host_status_detail: None,
        host_statuses: BTreeMap::from([(
            LOCAL_DEVICE_HOST_ID.to_owned(),
            DeviceHostStatusEntry {
                status: DeviceHostStatus::Ready,
                detail: None,
                android_discovery_incomplete: None,
                incomplete_platforms: None,
            },
        )]),
        devices,
        sessions,
        booting_devices: None,
        booted_by: None,
        onboarding_completed: true,
        agent_access_enabled: true,
        block_sensitive_apps: false,
        phone_secure_screen_curtain: false,
        protected_apps: None,
        project_agent_access: None,
        hub_base_path: DEVICE_HUB_ROUTE_PREFIX.to_owned(),
        revision: 1,
    }
}

fn minimal_png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    bytes.extend_from_slice(&13u32.to_be_bytes());
    bytes.extend_from_slice(b"IHDR");
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes
}

struct MockBackend {
    access_allowed: AtomicBool,
    phone_use_off: AtomicBool,
    phone_use_off_on_open: AtomicBool,
    revoke_on_open: AtomicBool,
    revoke_on_target: AtomicBool,
    open_calls: AtomicUsize,
    /// What waiting for a missing phone ends with: the phone listed again, or a refusal.
    reconnect: Mutex<Option<Result<DeviceSummary, DeviceError>>>,
    awaited: Mutex<Vec<String>>,
    support_off_on_await: AtomicBool,
    target_calls: AtomicUsize,
    close_calls: Mutex<Vec<DeviceCloseInput>>,
    state: Mutex<DeviceServiceState>,
    /// Why devices are paused, and whether that pause ends when asked.
    pause: Mutex<(Option<&'static str>, bool)>,
    pause_on_open: AtomicBool,
    /// The id a started device gets.
    started_as: Mutex<Option<String>>,
    local_host_base_url: Option<String>,
    screenshot_result: Mutex<Option<Result<DeviceScreenshot, DeviceError>>>,
}

impl MockBackend {
    fn new(
        access_allowed: bool,
        devices: Vec<DeviceSummary>,
        sessions: Vec<DeviceSession>,
    ) -> Self {
        Self {
            access_allowed: AtomicBool::new(access_allowed),
            phone_use_off: AtomicBool::new(false),
            phone_use_off_on_open: AtomicBool::new(false),
            revoke_on_open: AtomicBool::new(false),
            revoke_on_target: AtomicBool::new(false),
            open_calls: AtomicUsize::new(0),
            reconnect: Mutex::new(None),
            awaited: Mutex::new(Vec::new()),
            support_off_on_await: AtomicBool::new(false),
            target_calls: AtomicUsize::new(0),
            close_calls: Mutex::new(Vec::new()),
            state: Mutex::new(sample_state(devices, sessions)),
            pause: Mutex::new((None, false)),
            pause_on_open: AtomicBool::new(false),
            started_as: Mutex::new(None),
            local_host_base_url: None,
            screenshot_result: Mutex::new(Some(Ok(DeviceScreenshot {
                bytes: minimal_png(390, 844),
                mime_type: "image/png",
                width: None,
                height: None,
            }))),
        }
    }
}

#[async_trait]
impl DeviceBackend for MockBackend {
    async fn agent_access_allowed(&self) -> bool {
        self.access_allowed.load(Ordering::SeqCst)
    }

    fn phone_use_disabled(&self) -> bool {
        self.phone_use_off.load(Ordering::SeqCst)
    }

    async fn state(&self) -> DeviceServiceState {
        self.state.lock().unwrap().clone()
    }

    async fn list(&self) -> Result<DeviceServiceState, DeviceError> {
        Ok(self.state.lock().unwrap().clone())
    }

    async fn open(&self, input: DeviceOpenInput) -> Result<DeviceSession, DeviceError> {
        self.open_calls.fetch_add(1, Ordering::SeqCst);
        let started_as = self.started_as.lock().unwrap().clone();
        let device_id = started_as.unwrap_or(input.device_id);
        let session = DeviceSession {
            thread_id: input.thread_id,
            host_id: input
                .host_id
                .unwrap_or_else(|| LOCAL_DEVICE_HOST_ID.to_owned()),
            device_id,
            platform: input.platform,
            opened_at: "2026-12-03T00:00:00Z".to_owned(),
        };
        self.state.lock().unwrap().sessions.push(session.clone());
        if self.pause_on_open.load(Ordering::SeqCst) {
            for device in &mut self.state.lock().unwrap().devices {
                device.paused = Some(true);
            }
        }
        if self.revoke_on_open.load(Ordering::SeqCst) {
            self.access_allowed.store(false, Ordering::SeqCst);
        }
        if self.phone_use_off_on_open.load(Ordering::SeqCst) {
            self.phone_use_off.store(true, Ordering::SeqCst);
        }
        Ok(session)
    }

    async fn await_android_phone(
        &self,
        _host_id: &str,
        device_id: &str,
    ) -> Result<bool, DeviceError> {
        self.awaited.lock().unwrap().push(device_id.to_owned());
        if self.support_off_on_await.load(Ordering::SeqCst) {
            self.state.lock().unwrap().host_status = DeviceHostStatus::Disabled;
        }
        match self.reconnect.lock().unwrap().take() {
            Some(Ok(device)) => {
                self.state.lock().unwrap().devices.push(device);
                Ok(true)
            }
            Some(Err(err)) => Err(err),
            None => Ok(false),
        }
    }

    fn pause_source(&self, _host_id: &str, _device_id: &str) -> Option<&'static str> {
        self.pause.lock().unwrap().0
    }

    async fn recover_transition_pause(&self, _host_id: &str, device_id: &str) -> bool {
        let ends = self.pause.lock().unwrap().1;
        if ends {
            let mut state = self.state.lock().unwrap();
            for device in state.devices.iter_mut().filter(|d| d.id == device_id) {
                device.paused = None;
            }
        }
        ends
    }

    async fn close(&self, input: DeviceCloseInput) -> Result<(), DeviceError> {
        self.close_calls.lock().unwrap().push(input);
        Ok(())
    }

    async fn screenshot(
        &self,
        _host_id: Option<&str>,
        _device_id: &str,
    ) -> Result<DeviceScreenshot, DeviceError> {
        self.screenshot_result
            .lock()
            .unwrap()
            .take()
            .expect("screenshot_result configured")
    }

    fn local_host_base_url(&self) -> Option<String> {
        self.local_host_base_url.clone()
    }

    async fn agent_target(
        &self,
        _thread_id: &str,
        _host_id: &str,
        device_id: &str,
        platform: DevicePlatform,
    ) -> Result<AgentDeviceTargetInfo, DeviceError> {
        self.target_calls.fetch_add(1, Ordering::SeqCst);
        if self.revoke_on_target.load(Ordering::SeqCst) {
            self.access_allowed.store(false, Ordering::SeqCst);
        }
        Ok(AgentDeviceTargetInfo {
            command: String::new(),
            target_args: Vec::new(),
            quick_start: format!(
                "Drive {device_id} ({}) with screen.phone() inside goat_screen_run.",
                platform.as_str()
            ),
        })
    }
}

#[tokio::test]
async fn permission_gate_blocks_list_open_screenshot_but_allows_close() {
    let caller = test_caller("thr-1");
    let backend = MockBackend::new(
        false,
        vec![sample_device("ios-1", "local", DevicePlatform::Ios, true)],
        vec![sample_session("thr-1", "local", "ios-1")],
    );

    for (path, args) in [
        ("device.list", json!({})),
        ("device.open", json!({})),
        ("device.screenshot", json!({})),
    ] {
        let err = handle_with_backend(&backend, &caller, path, args)
            .await
            .error()
            .expect("expected permission error")
            .clone();
        assert_eq!(err.code, ErrorCode::PermissionDenied, "{path}");
        assert_eq!(err.reason, "device_access_disabled", "{path}");
    }
    assert_eq!(backend.open_calls.load(Ordering::SeqCst), 0);
    let close_res = handle_with_backend(&backend, &caller, "device.close", json!({})).await;
    assert!(
        close_res.is_ok(),
        "device.close must succeed when revoked: {close_res:?}"
    );
    assert_eq!(backend.close_calls.lock().unwrap().len(), 1);
}

/// The refusals an agent relays name the page GOAT 2 has (Settings → Devices), not GOAT 1's
/// Settings → Integrations → Devices, which does not exist here.
#[tokio::test]
async fn refusals_name_the_settings_devices_page() {
    let caller = test_caller("thr-copy");
    let access_off = MockBackend::new(false, vec![], vec![]);
    let err = handle_with_backend(&access_off, &caller, "device.list", json!({}))
        .await
        .error()
        .expect("agent access off")
        .clone();
    assert_eq!(err.reason, "device_access_disabled");
    assert!(
        err.message
            .contains("Settings → Devices → Agent device access"),
        "{}",
        err.message
    );
    assert!(!err.message.contains("Integrations"), "{}", err.message);
    let support_off = MockBackend::new(true, vec![], vec![]);
    support_off.state.lock().unwrap().host_status = DeviceHostStatus::Disabled;
    for path in ["device.list", "device.open"] {
        let err = handle_with_backend(&support_off, &caller, path, json!({}))
            .await
            .error()
            .expect("device support off")
            .clone();
        assert_eq!(err.reason, "device_support_disabled", "{path}");
        assert!(
            err.message.contains("Settings → Devices → Device support"),
            "{path}: {}",
            err.message
        );
    }
}

#[tokio::test]
async fn device_open_revocation_mid_boot_and_mid_target_releases_session() {
    let caller = test_caller("thr-revoke");

    let mid_boot = MockBackend::new(
        true,
        vec![sample_device("ios-1", "local", DevicePlatform::Ios, false)],
        vec![],
    );
    mid_boot.revoke_on_open.store(true, Ordering::SeqCst);
    let err = handle_with_backend(&mid_boot, &caller, "device.open", json!({}))
        .await
        .error()
        .expect("must fail after mid-boot revocation")
        .clone();
    assert_eq!(err.code, ErrorCode::PermissionDenied);
    assert_eq!(err.reason, "device_access_disabled");
    assert_eq!(mid_boot.open_calls.load(Ordering::SeqCst), 1);
    assert_eq!(mid_boot.target_calls.load(Ordering::SeqCst), 0);
    {
        let closes = mid_boot.close_calls.lock().unwrap();
        assert_eq!(closes.len(), 1);
        assert_eq!(closes[0].device_id.as_deref(), Some("ios-1"));
        assert_eq!(closes[0].shutdown, Some(false));
    }

    let mid_target = MockBackend::new(
        true,
        vec![sample_device("ios-1", "local", DevicePlatform::Ios, true)],
        vec![],
    );
    mid_target.revoke_on_target.store(true, Ordering::SeqCst);
    let err = handle_with_backend(&mid_target, &caller, "device.open", json!({}))
        .await
        .error()
        .expect("must fail after mid-target revocation")
        .clone();
    assert_eq!(err.code, ErrorCode::PermissionDenied);
    assert_eq!(err.reason, "device_access_disabled");
    assert_eq!(mid_target.target_calls.load(Ordering::SeqCst), 1);
    let closes = mid_target.close_calls.lock().unwrap();
    assert_eq!(closes.len(), 1);
    assert_eq!(closes[0].device_id.as_deref(), Some("ios-1"));
    assert_eq!(closes[0].shutdown, Some(false));
}

#[test]
fn pick_device_follows_explicit_session_booted_ios_priority() {
    let state = sample_state(
        vec![
            sample_device("and-1", "local", DevicePlatform::Android, false),
            sample_device("ios-1", "local", DevicePlatform::Ios, false),
            sample_device("ios-booted", "local", DevicePlatform::Ios, true),
            sample_device("ios-open", "local", DevicePlatform::Ios, false),
        ],
        vec![sample_session("thr-a", "local", "ios-open")],
    );

    assert_eq!(
        pick_device(&state, "thr-a", Some("and-1"), None, None)
            .unwrap()
            .id,
        "and-1"
    );
    assert_eq!(
        pick_device(&state, "thr-a", None, None, None).unwrap().id,
        "ios-open"
    );
    assert_eq!(
        pick_device(&state, "thr-b", None, None, None).unwrap().id,
        "ios-booted"
    );

    let unbooted = sample_state(
        vec![
            sample_device("and-1", "local", DevicePlatform::Android, false),
            sample_device("ios-1", "local", DevicePlatform::Ios, false),
        ],
        vec![],
    );
    assert_eq!(
        pick_device(&unbooted, "thr-b", None, None, None)
            .unwrap()
            .id,
        "ios-1"
    );
    assert_eq!(
        pick_device(
            &unbooted,
            "thr-b",
            None,
            Some(DevicePlatform::Android),
            None
        )
        .unwrap()
        .id,
        "and-1"
    );
}

#[tokio::test]
async fn device_screenshot_returns_image_block_and_formats_hub_rejected() {
    let caller = test_caller("thr-shot");
    let backend = MockBackend::new(
        true,
        vec![sample_device("ios-1", "local", DevicePlatform::Ios, true)],
        vec![sample_session("thr-shot", "local", "ios-1")],
    );
    match handle_with_backend(&backend, &caller, "device.screenshot", json!({})).await {
        SurfaceResult::Ok { value, images, .. } => {
            assert_eq!(value["screenshot"]["mimeType"], "image/png");
            assert_eq!(value["screenshot"]["width"], 390);
            assert_eq!(value["screenshot"]["height"], 844);
            assert_eq!(images.len(), 1);
            assert_eq!(value["imageRef"], images[0].image_ref);
            assert_eq!(images[0].mime_type, "image/png");
        }
        other => panic!("expected Ok with image, got {other:?}"),
    }

    *backend.screenshot_result.lock().unwrap() = Some(Err(DeviceError::operation_failed(
        "screenshot",
        "hub_rejected",
        "Device screenshot failed: The device hub could not complete the request.",
        true,
    )));
    let err = handle_with_backend(&backend, &caller, "device.screenshot", json!({}))
        .await
        .error()
        .expect("expected error")
        .clone();
    assert_eq!(err.code, ErrorCode::Unavailable);
    assert!(err.message.contains("goat_device_list"));
    assert!(err.message.contains("goat_device_open"));
}

#[tokio::test]
async fn device_open_on_physical_ios_includes_bridge_metadata() {
    let caller = test_caller("thr-phys-open");
    let mut phys = sample_device(
        "00008140-001A2B3C4D5E6F7A",
        "local",
        DevicePlatform::Ios,
        true,
    );
    phys.physical = true;
    phys.transport = Some("usb".to_owned());
    let mut backend = MockBackend::new(true, vec![phys], vec![]);
    backend.local_host_base_url = Some("http://127.0.0.1:41234".to_owned());
    match handle_with_backend(
        &backend,
        &caller,
        "device.open",
        json!({ "deviceId": "00008140-001A2B3C4D5E6F7A" }),
    )
    .await
    {
        SurfaceResult::Ok { value, .. } => {
            assert_eq!(value["physicalIos"]["udid"], "00008140-001A2B3C4D5E6F7A");
            assert_eq!(value["physicalIos"]["baseUrl"], "http://127.0.0.1:41234");
            assert_eq!(
                value["physicalIos"]["basePath"],
                "/api/device/physical-ios/00008140-001A2B3C4D5E6F7A"
            );
            assert_eq!(value["physicalIos"]["transport"], "usb");
        }
        other => panic!("expected Ok with physicalIos metadata, got {other:?}"),
    }
}

fn physical(mut d: DeviceSummary, transport: &str) -> DeviceSummary {
    d.physical = true;
    d.booted = true;
    d.transport = Some(transport.to_owned());
    d
}

/// GAP-7: with no deviceId, a plugged-in phone listed first (and booted) must not win over a
/// simulator or emulator; it is picked only when no virtual device exists.
#[test]
fn pick_device_prefers_virtual_devices_over_plugged_in_phones() {
    let state = sample_state(
        vec![
            physical(
                sample_device("iphone-usb", "local", DevicePlatform::Ios, true),
                "usb",
            ),
            physical(
                sample_device("pixel-usb", "local", DevicePlatform::Android, true),
                "usb",
            ),
            sample_device("ios-sim", "local", DevicePlatform::Ios, false),
            sample_device("and-emu", "local", DevicePlatform::Android, false),
        ],
        vec![],
    );
    assert_eq!(
        pick_device(&state, "thr-x", None, None, None).unwrap().id,
        "ios-sim"
    );
    assert_eq!(
        pick_device(&state, "thr-x", None, Some(DevicePlatform::Android), None)
            .unwrap()
            .id,
        "and-emu"
    );
    // Explicit ids and the thread's open session still reach the phone.
    assert_eq!(
        pick_device(&state, "thr-x", Some("iphone-usb"), None, None)
            .unwrap()
            .id,
        "iphone-usb"
    );
    let with_session = sample_state(
        state.devices.clone(),
        vec![sample_session("thr-x", "local", "iphone-usb")],
    );
    assert_eq!(
        pick_device(&with_session, "thr-x", None, None, None)
            .unwrap()
            .id,
        "iphone-usb"
    );
    // Only phones attached: fall back to them.
    let phones_only = sample_state(
        vec![physical(
            sample_device("iphone-usb", "local", DevicePlatform::Ios, true),
            "usb",
        )],
        vec![],
    );
    assert_eq!(
        pick_device(&phones_only, "thr-x", None, None, None)
            .unwrap()
            .id,
        "iphone-usb"
    );
}

/// An agent cannot open a device the person paused (emergency stop marks physical phones paused).
#[tokio::test]
async fn device_open_refuses_paused_device_before_opening() {
    let caller = test_caller("thr-paused");
    let mut phone = physical(
        sample_device("pixel-usb", "local", DevicePlatform::Android, true),
        "usb",
    );
    phone.paused = Some(true);
    let backend = MockBackend::new(true, vec![phone], vec![]);
    let err = handle_with_backend(
        &backend,
        &caller,
        "device.open",
        json!({"deviceId": "pixel-usb"}),
    )
    .await
    .error()
    .expect("paused device refused")
    .clone();
    assert_eq!(err.reason, "device_paused");
    assert_eq!(backend.open_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn and01_mcp_device_open_and_screenshot_resolve_android_avd_alias() {
    let caller = test_caller("thr-and01");
    let mut emu = sample_device("emulator-5554", "local", DevicePlatform::Android, true);
    emu.name = "goat-dev".to_owned();
    let backend = MockBackend::new(
        true,
        vec![emu],
        vec![DeviceSession {
            thread_id: "thr-and01".to_owned(),
            host_id: "local".to_owned(),
            device_id: "emulator-5554".to_owned(),
            platform: DevicePlatform::Android,
            opened_at: "2026-12-08T00:00:00Z".to_owned(),
        }],
    );

    // Warm device.open({ deviceId: "goat-dev" }) resolves booted emulator-5554.
    let open_res = handle_with_backend(
        &backend,
        &caller,
        "device.open",
        json!({ "deviceId": "goat-dev" }),
    )
    .await;
    match &open_res {
        SurfaceResult::Ok { value, .. } => {
            assert!(
                value.get("agentDevice").is_none(),
                "retired external CLI agentDevice object must be omitted for simulators/emulators: {value}"
            );
            assert!(
                value["quickStart"]
                    .as_str()
                    .is_some_and(|s| s.contains("screen.phone()")),
                "quickStart must guide screen.phone(): {value}"
            );
        }
        other => panic!("warm device.open('goat-dev') must succeed: {other:?}"),
    }

    // device.screenshot({ deviceId: "goat-dev" }) finds the open emulator-5554 session.
    let shot_res = handle_with_backend(
        &backend,
        &caller,
        "device.screenshot",
        json!({ "deviceId": "goat-dev" }),
    )
    .await;
    assert!(
        shot_res.error().is_none(),
        "device.screenshot('goat-dev') must resolve open emulator-5554 session: {shot_res:?}"
    );
}

#[tokio::test]
async fn phone_use_off_refuses_device_paths_releases_a_mid_open_session_and_keeps_close() {
    let caller = test_caller("thr-phone-off");
    let backend = MockBackend::new(
        true,
        vec![sample_device("ios-1", "local", DevicePlatform::Ios, true)],
        vec![sample_session("thr-phone-off", "local", "ios-1")],
    );
    backend.phone_use_off.store(true, Ordering::SeqCst);
    for path in ["device.list", "device.open", "device.screenshot"] {
        let err = handle_with_backend(&backend, &caller, path, json!({}))
            .await
            .error()
            .expect("phone-use off refuses")
            .clone();
        assert_eq!(err.code, ErrorCode::PermissionDenied, "{path}");
        assert_eq!(err.reason, "skill_disabled", "{path}");
    }
    assert_eq!(backend.open_calls.load(Ordering::SeqCst), 0);
    assert!(
        handle_with_backend(&backend, &caller, "device.close", json!({}))
            .await
            .is_ok()
    );

    // Back on: the screenshot comes through again.
    backend.phone_use_off.store(false, Ordering::SeqCst);
    assert!(
        handle_with_backend(&backend, &caller, "device.screenshot", json!({}))
            .await
            .is_ok()
    );

    // Turned off while the device boots: the session is released and nothing is returned.
    let mid_open = MockBackend::new(
        true,
        vec![sample_device("ios-1", "local", DevicePlatform::Ios, false)],
        vec![],
    );
    mid_open.phone_use_off_on_open.store(true, Ordering::SeqCst);
    let err = handle_with_backend(&mid_open, &caller, "device.open", json!({}))
        .await
        .error()
        .expect("must fail after phone-use is turned off mid-open")
        .clone();
    assert_eq!(err.reason, "skill_disabled");
    assert_eq!(mid_open.target_calls.load(Ordering::SeqCst), 0);
    assert_eq!(mid_open.close_calls.lock().unwrap().len(), 1);
}

/// Plan 2026-12-09 S13: only an active thread in a known project or an active project-less thread reaches
/// the access check; every other caller outcome is refused with its own reason, lookups failing closed.
#[test]
fn caller_project_outcomes_fail_closed() {
    type Card<'a> = Option<(bool, Option<&'a str>)>;
    let known = |id: &str| Ok::<bool, ()>(id == "prj-a");
    let cases: [(Card, CallerProject); 6] = [
        (
            Some((false, Some("prj-a"))),
            CallerProject::Project("prj-a".into()),
        ),
        (Some((false, None)), CallerProject::Projectless),
        (Some((true, Some("prj-a"))), CallerProject::Archived),
        (Some((true, None)), CallerProject::Archived),
        (None, CallerProject::UnknownCaller),
        (
            Some((false, Some("prj-gone"))),
            CallerProject::MissingProject,
        ),
    ];
    for (card, want) in cases {
        assert_eq!(CallerProject::classify(card, known), want, "{card:?}");
    }
    assert_eq!(
        CallerProject::classify(Some((false, Some("prj-a"))), |_| Err(())),
        CallerProject::LookupFailed
    );

    assert_eq!(
        CallerProject::Project("p".into()).access_scope(),
        Ok(Some("p".into()))
    );
    assert_eq!(CallerProject::Projectless.access_scope(), Ok(None));
    for (outcome, reason, retryable) in [
        (CallerProject::Archived, "thread_archived", false),
        (CallerProject::UnknownCaller, "caller_unknown", false),
        (CallerProject::MissingProject, "project_missing", false),
        (CallerProject::LookupFailed, "project_lookup_failed", true),
    ] {
        let (got, message, again) = outcome.clone().access_scope().unwrap_err();
        assert_eq!((got, again), (reason, retryable), "{outcome:?}");
        assert!(
            !message.contains("Agent device access"),
            "{outcome:?}: {message}"
        );
    }
}

/// The listing before the open can fall into the moment a phone re-enumerates on USB.
#[tokio::test]
async fn device_open_waits_for_a_phone_the_listing_just_missed() {
    let caller = test_caller("thr-usb");
    let open = json!({ "deviceId": "R3CT00FAKE", "platform": "android" });
    let phone = || {
        let mut phone = sample_device("R3CT00FAKE", "local", DevicePlatform::Android, true);
        phone.physical = true;
        phone
    };

    let back = MockBackend::new(true, vec![], vec![]);
    *back.reconnect.lock().unwrap() = Some(Ok(phone()));
    let res = handle_with_backend(&back, &caller, "device.open", open.clone()).await;
    assert!(res.is_ok(), "{res:?}");
    assert_eq!(back.open_calls.load(Ordering::SeqCst), 1);

    // A person's pause still refuses the phone that came back.
    let paused = MockBackend::new(true, vec![], vec![]);
    let mut paused_phone = phone();
    paused_phone.paused = Some(true);
    *paused.reconnect.lock().unwrap() = Some(Ok(paused_phone));
    let err = handle_with_backend(&paused, &caller, "device.open", open.clone())
        .await
        .error()
        .expect("paused")
        .clone();
    assert_eq!(err.reason, "device_paused");

    let gone = MockBackend::new(true, vec![], vec![]);
    let err = handle_with_backend(&gone, &caller, "device.open", open.clone())
        .await
        .error()
        .expect("still gone")
        .clone();
    assert_eq!(err.reason, "device_not_found");

    let locked_out = MockBackend::new(true, vec![], vec![]);
    *locked_out.reconnect.lock().unwrap() =
        Some(Err(DeviceError::android_unauthorized("R3CT00FAKE")));
    let err = handle_with_backend(&locked_out, &caller, "device.open", open)
        .await
        .error()
        .expect("unauthorized")
        .clone();
    assert_eq!(err.reason, "device_unauthorized");
    assert!(
        err.message.contains("Allow USB debugging"),
        "{}",
        err.message
    );
    for backend in [&gone, &locked_out, &paused] {
        assert_eq!(backend.open_calls.load(Ordering::SeqCst), 0);
    }

    // Device support turned off meanwhile is said as such.
    let off = MockBackend::new(true, vec![], vec![]);
    off.support_off_on_await.store(true, Ordering::SeqCst);
    let args = json!({ "deviceId": "R3CT00FAKE" });
    let err = handle_with_backend(&off, &caller, "device.open", args)
        .await
        .error()
        .expect("support off")
        .clone();
    assert_eq!(err.reason, "device_support_disabled");

    // Nothing to wait for: a listed device, no id, or an iPhone.
    let listed = MockBackend::new(true, vec![phone()], vec![]);
    let args = json!({ "deviceId": "R3CT00FAKE" });
    assert!(
        handle_with_backend(&listed, &caller, "device.open", args)
            .await
            .is_ok()
    );
    let empty = MockBackend::new(true, vec![], vec![]);
    for args in [json!({}), json!({ "deviceId": "x", "platform": "ios" })] {
        assert!(
            !handle_with_backend(&empty, &caller, "device.open", args)
                .await
                .is_ok()
        );
    }
    assert!(listed.awaited.lock().unwrap().is_empty());
    assert!(empty.awaited.lock().unwrap().is_empty());
}

/// An emulator or simulator that no person paused opens again without a person (#7070). One that a
/// person paused, and one that cannot be recovered, are refused with the real reason.
#[tokio::test]
async fn device_open_recovers_a_virtual_device_and_names_the_real_reason() {
    let caller = test_caller("thr-7070");
    for (id, platform) in [
        ("emulator-5554", DevicePlatform::Android),
        ("0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB", DevicePlatform::Ios),
    ] {
        // (booted, source, ends, opened, message of the refusal)
        let cases = [
            (true, "sidecar_transition", true, 1, None),
            (false, "sidecar_transition", true, 1, None),
            (false, "unknown", true, 1, None),
            (
                true,
                "sidecar_transition",
                false,
                0,
                Some("No person is known to have paused it"),
            ),
            (
                false,
                "sidecar_transition",
                false,
                1,
                Some("No person is known to have paused it"),
            ),
            (true, "unknown", false, 0, Some("does not know by whom")),
            (
                true,
                "human_takeover",
                false,
                0,
                Some("a person is using it"),
            ),
            (true, "operator", false, 0, Some("paused by the person")),
            (false, "operator", false, 0, Some("paused by the person")),
            (
                true,
                "emergency_stop",
                false,
                0,
                Some("paused by the person"),
            ),
        ];
        for (booted, source, ends, opened, refusal) in cases {
            let case = format!("{id} booted: {booted}, {source}, ends: {ends}");
            let mut device = sample_device(id, "local", platform, booted);
            device.paused = Some(true);
            let backend = MockBackend::new(true, vec![device], vec![]);
            *backend.pause.lock().unwrap() = (Some(source), ends);
            let args = json!({ "deviceId": id });
            let res = handle_with_backend(&backend, &caller, "device.open", args).await;
            assert_eq!(backend.open_calls.load(Ordering::SeqCst), opened, "{case}");
            let closed = backend.close_calls.lock().unwrap().len();
            let Some(message) = refusal else {
                assert!(res.is_ok(), "{case}: {res:?}");
                assert_eq!(closed, 0, "{case}");
                continue;
            };
            let err = res.error().expect("refused").clone();
            assert_eq!(err.reason, "device_paused", "{case}");
            assert!(err.message.contains(message), "{case}: {}", err.message);
            // A session opened to start the device does not stay.
            assert_eq!(closed, opened, "{case}");
            let transition = source == "sidecar_transition";
            assert_eq!(
                err.message.contains("by the person"),
                !transition && refusal == Some("paused by the person"),
                "{case}"
            );
        }
    }
}

/// A virtual device that is off is listed under its name and gets its serial when it starts. A
/// person's pause of that serial still holds.
#[tokio::test]
async fn device_open_checks_the_pause_of_the_device_that_started() {
    let caller = test_caller("thr-7070-avd");
    for (source, ends) in [("operator", false), ("sidecar_transition", true)] {
        let off = sample_device("goat-dev", "local", DevicePlatform::Android, false);
        let mut serial = sample_device("emulator-5554", "local", DevicePlatform::Android, true);
        serial.paused = Some(true);
        let backend = MockBackend::new(true, vec![off, serial], vec![]);
        *backend.pause.lock().unwrap() = (Some(source), ends);
        *backend.started_as.lock().unwrap() = Some("emulator-5554".to_owned());
        let args = json!({ "deviceId": "goat-dev" });
        let res = handle_with_backend(&backend, &caller, "device.open", args).await;
        assert_eq!(res.is_ok(), ends, "{source}: {res:?}");
        let closed = backend.close_calls.lock().unwrap().len();
        assert_eq!(closed, usize::from(!ends), "{source}");
    }
}

/// A session the thread had before stays open when the device was paused meanwhile, and a pause
/// without a known source blames nobody.
#[tokio::test]
async fn device_open_keeps_an_earlier_session_and_blames_nobody_without_a_source() {
    let caller = test_caller("thr-7070-again");
    let device = sample_device("emulator-5554", "local", DevicePlatform::Android, true);
    for had_session in [true, false] {
        let session = sample_session("thr-7070-again", "local", "emulator-5554");
        let sessions = if had_session { vec![session] } else { vec![] };
        let backend = MockBackend::new(true, vec![device.clone()], sessions);
        backend.pause_on_open.store(true, Ordering::SeqCst);
        let args = json!({ "deviceId": "emulator-5554" });
        let res = handle_with_backend(&backend, &caller, "device.open", args).await;
        let err = res.error().expect("refused").clone();
        assert_eq!(err.reason, "device_paused");
        assert!(!err.message.contains("by the person"), "{}", err.message);
        let closed = backend.close_calls.lock().unwrap().len();
        assert_eq!(closed, usize::from(!had_session));
    }
}
