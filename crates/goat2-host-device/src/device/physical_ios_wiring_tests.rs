use std::sync::{
    Arc, Mutex as StdMutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use async_trait::async_trait;
use axum::http::StatusCode;
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

use super::test_support::{
    FakeDeviceHost, FakeHubDevice, disable_device_support, enable_device_support,
    usb_control_default_off,
};
use super::{DeviceIdleConfig, DeviceService, PhysicalIosFactory, proxy, proxy_tests};
use crate::physical_ios::*;

#[derive(Debug, Clone, PartialEq, Eq)]
enum BackendCall {
    ListDevices,
    ForegroundState(String),
    Screenshot(String),
    Observe(String),
    WaitStable(String),
    WaitAuth(String),
    PairWifi {
        udid: String,
        wifi_host: Option<String>,
    },
    ListApps(String),
    SpringboardIcons(String),
    SendInput {
        udid: String,
        kind: String,
    },
    LaunchApp {
        udid: String,
        bundle_id: String,
    },
    RevokeControl {
        udid: String,
        epoch: u64,
    },
    ReleaseHid(String),
    StopMediaStream {
        udid: String,
        stop_all: bool,
    },
    CloseTunnel(String),
    StopSidecar,
}

struct FakeState {
    devices: Vec<PhysicalDeviceInfo>,
    foreground: ForegroundState,
    calls: Vec<BackendCall>,
    keep_awake_calls: Vec<(String, bool)>,
    keep_awake_ok: bool,
    input_orientations: Vec<Orientation>,
    stream_formats: Vec<&'static str>,
    revoke_error: Option<PhysicalIosError>,
    stop_media_delay: Duration,
    stop_media_error: Option<PhysicalIosError>,
    list_devices_error: Option<PhysicalIosError>,
    next_obs_counter: u32,
    apps: Vec<InstalledAppInfo>,
    stream_ws_url: String,
    fg_entered: Option<Arc<tokio::sync::Notify>>,
    fg_release: Option<Arc<tokio::sync::Notify>>,
    revoke_hold_udid: Option<String>,
    revoke_entered: Option<Arc<tokio::sync::Notify>>,
    revoke_release: Option<Arc<tokio::sync::Notify>>,
    revoke_observed_udid: Option<String>,
    revoke_observed_notify: Option<Arc<tokio::sync::Notify>>,
    /// When set, `screenshot_png` fails with this (a locked or unconfirmed screen).
    screenshot_error: Option<PhysicalIosError>,
    /// When set, `screenshot_png` answers these bytes instead of [fake_png].
    screenshot_bytes: Option<Vec<u8>>,
}

impl Default for FakeState {
    fn default() -> Self {
        Self {
            devices: vec![
                PhysicalDeviceInfo {
                    udid: "00008140-001A2B3C4D5E6F7A".into(),
                    name: "Test iPhone 17".into(),
                    product_type: "iPhone17,3".into(),
                    device_class: DeviceClass::Iphone,
                    ios_version: "27.2.1".into(),
                    transport: TransportKind::Usb,
                    paired_wifi: true,
                    locked: Some(false),
                    developer_mode: None,
                    paused: false,
                    allow_control: false,
                    orientation: Orientation::Portrait,
                    scale_factor: 3.0,
                    scale_factor_estimated: true,
                    host_id: Some("local".into()),
                    wifi_host: None,
                },
                PhysicalDeviceInfo {
                    udid: "00008140-IPAD166000000001".into(),
                    name: "Test iPad Pro".into(),
                    product_type: "iPad16,6".into(),
                    device_class: DeviceClass::Ipad,
                    ios_version: "27.2.1".into(),
                    transport: TransportKind::Wifi,
                    paired_wifi: true,
                    locked: Some(false),
                    developer_mode: None,
                    paused: false,
                    allow_control: false,
                    orientation: Orientation::LandscapeLeft,
                    scale_factor: 2.0,
                    scale_factor_estimated: false,
                    host_id: Some("lan-mac-mini".into()),
                    wifi_host: Some("10.0.0.55".into()),
                },
            ],
            foreground: ForegroundState {
                bundle_id: Some("com.apple.mobilesafari".into()),
                locked: false,
                incoming_call_detected: false,
                top_banner_detected: false,
                observed_bundle_ids: vec![],
            },
            calls: Vec::new(),
            keep_awake_calls: Vec::new(),
            keep_awake_ok: true,
            input_orientations: Vec::new(),
            stream_formats: Vec::new(),
            revoke_error: None,
            stop_media_delay: Duration::ZERO,
            stop_media_error: None,
            list_devices_error: None,
            next_obs_counter: 0,
            apps: vec![
                InstalledAppInfo {
                    bundle_id: "com.apple.mobilesafari".into(),
                    name: "Safari".into(),
                    version: Some("27.0".into()),
                    blocked: false,
                },
                InstalledAppInfo {
                    bundle_id: "com.apple.Passbook".into(),
                    name: "Wallet".into(),
                    version: Some("27.0".into()),
                    blocked: false,
                },
                InstalledAppInfo {
                    bundle_id: "com.viva.republica.toss".into(),
                    name: "Toss".into(),
                    version: Some("5.1".into()),
                    blocked: false,
                },
            ],
            stream_ws_url: "ws://127.0.0.1:1/devices/00008140-001A2B3C4D5E6F7A/stream.hevc".into(),
            fg_entered: None,
            fg_release: None,
            revoke_hold_udid: None,
            revoke_entered: None,
            revoke_release: None,
            revoke_observed_udid: None,
            revoke_observed_notify: None,
            screenshot_error: None,
            screenshot_bytes: None,
        }
    }
}

struct FakePhysicalIosBackend {
    state: StdMutex<FakeState>,
}

impl FakePhysicalIosBackend {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: StdMutex::new(FakeState::default()),
        })
    }

    fn calls(&self) -> Vec<BackendCall> {
        self.state.lock().unwrap().calls.clone()
    }
}

#[async_trait]
impl PhysicalIosBackend for FakePhysicalIosBackend {
    async fn list_devices(&self) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError> {
        let mut s = self.state.lock().unwrap();
        s.calls.push(BackendCall::ListDevices);
        if let Some(err) = s.list_devices_error.clone() {
            return Err(err);
        }
        Ok(s.devices.clone())
    }

    async fn check_open_readiness(&self, udid: &str) -> Result<(), PhysicalIosError> {
        let s = self.state.lock().unwrap();
        if s.devices
            .iter()
            .any(|d| d.udid.eq_ignore_ascii_case(udid) && d.developer_mode == Some(false))
        {
            return Err(PhysicalIosError::DeveloperModeDisabled);
        }
        if !s.devices.iter().any(|d| d.udid.eq_ignore_ascii_case(udid)) {
            return Err(PhysicalIosError::NotFound);
        }
        Ok(())
    }

    async fn foreground_state(&self, udid: &str) -> Result<ForegroundState, PhysicalIosError> {
        let (entered, release) = {
            let mut s = self.state.lock().unwrap();
            s.calls.push(BackendCall::ForegroundState(udid.into()));
            (s.fg_entered.clone(), s.fg_release.clone())
        };
        if let Some(n) = entered {
            n.notify_one();
        }
        if let Some(n) = release {
            n.notified().await;
        }
        Ok(self.state.lock().unwrap().foreground.clone())
    }

    async fn screenshot_png(&self, udid: &str) -> Result<Vec<u8>, PhysicalIosError> {
        let mut s = self.state.lock().unwrap();
        s.calls.push(BackendCall::Screenshot(udid.into()));
        if let Some(err) = s.screenshot_error.clone() {
            return Err(err);
        }
        Ok(s.screenshot_bytes
            .clone()
            .unwrap_or_else(|| super::test_support::fake_png(1170, 2532)))
    }

    async fn observe(
        &self,
        udid: &str,
        opts: ObserveOptions,
    ) -> Result<ObserveResult, PhysicalIosError> {
        let mut s = self.state.lock().unwrap();
        s.calls.push(BackendCall::Observe(udid.into()));
        s.next_obs_counter += 1;
        let obs_id = format!("obs-{}", s.next_obs_counter);
        let prev = (s.next_obs_counter > 1).then(|| format!("obs-{}", s.next_obs_counter - 1));
        let fg = s.foreground.clone();
        Ok(ObserveResult {
            observation_id: obs_id,
            geometry: ScreenGeometry {
                width: 1179,
                height: 2556,
                point_width: 393.0,
                point_height: 852.0,
                scale: 3.0,
                scale_estimated: false,
                orientation: Orientation::Portrait,
                device_class: DeviceClass::Iphone,
            },
            screen_diff: ScreenDiff {
                changed: true,
                diff_ratio: 0.12,
                previous_observation_id: prev,
            },
            elements: vec![
                ObservedElement {
                    ref_id: "@e1".into(),
                    label: "Search".into(),
                    text: Some("Search".into()),
                    role: Some("button".into()),
                    bbox: NormalizedBox {
                        x: 0.1,
                        y: 0.05,
                        width: 0.2,
                        height: 0.06,
                    },
                    center: [0.2, 0.08],
                    source: ElementSource::Matched,
                    confidence: Some(0.98),
                },
                ObservedElement {
                    ref_id: "@e2".into(),
                    label: "Submit".into(),
                    text: Some("Submit".into()),
                    role: Some("button".into()),
                    bbox: NormalizedBox {
                        x: 0.3,
                        y: 0.5,
                        width: 0.4,
                        height: 0.08,
                    },
                    center: [0.5, 0.54],
                    source: ElementSource::Ax,
                    confidence: None,
                },
            ],
            ocr_available: false,
            incoming_call_detected: fg.incoming_call_detected,
            top_banner_detected: fg.top_banner_detected,
            foreground_bundle_id: fg.bundle_id,
            locked: fg.locked,
            image_png_base64: opts.include_image.then(|| "iVBORw0KGgo=".into()),
        })
    }

    async fn wait_stable(
        &self,
        udid: &str,
        _opts: WaitStableOptions,
    ) -> Result<WaitStableResult, PhysicalIosError> {
        let mut s = self.state.lock().unwrap();
        s.calls.push(BackendCall::WaitStable(udid.into()));
        Ok(WaitStableResult {
            settled: true,
            elapsed_ms: 120,
            frames_checked: 3,
            final_diff_ratio: 0.002,
        })
    }

    async fn wait_auth(
        &self,
        udid: &str,
        _opts: WaitAuthOptions,
    ) -> Result<WaitAuthResult, PhysicalIosError> {
        let mut s = self.state.lock().unwrap();
        s.calls.push(BackendCall::WaitAuth(udid.into()));
        Ok(WaitAuthResult {
            settled: true,
            elapsed_ms: 450,
            locked: false,
            non_status_bar_diff_ratio: 0.24,
        })
    }

    async fn pair_wifi(
        &self,
        udid: &str,
        wifi_host: Option<&str>,
    ) -> Result<PairWifiResult, PhysicalIosError> {
        let mut s = self.state.lock().unwrap();
        s.calls.push(BackendCall::PairWifi {
            udid: udid.into(),
            wifi_host: wifi_host.map(str::to_owned),
        });
        Ok(PairWifiResult {
            udid: udid.into(),
            paired: true,
            address: wifi_host
                .map(str::to_owned)
                .or_else(|| Some("192.168.1.42".into())),
        })
    }

    async fn list_apps(&self, udid: &str) -> Result<Vec<InstalledAppInfo>, PhysicalIosError> {
        let mut s = self.state.lock().unwrap();
        s.calls.push(BackendCall::ListApps(udid.into()));
        Ok(s.apps.clone())
    }

    async fn springboard_icons(
        &self,
        udid: &str,
    ) -> Result<SpringBoardIconState, PhysicalIosError> {
        let mut s = self.state.lock().unwrap();
        s.calls.push(BackendCall::SpringboardIcons(udid.into()));
        Ok(SpringBoardIconState {
            pages: json!([["com.apple.mobilesafari"]]),
            dock: json!(["com.apple.mobilephone"]),
        })
    }

    async fn send_input(
        &self,
        udid: &str,
        command: PhysicalInputCommand,
        _control_epoch: u64,
        orientation: Orientation,
    ) -> Result<(), PhysicalIosError> {
        self.state
            .lock()
            .unwrap()
            .input_orientations
            .push(orientation);
        let kind = match command {
            PhysicalInputCommand::Tap { .. } => "tap",
            PhysicalInputCommand::TapRef { .. } => "tap_ref",
            PhysicalInputCommand::Swipe { .. } => "swipe",
            PhysicalInputCommand::TypeText {
                strategy: Some(TextInputStrategy::PasteboardCmdV),
                ..
            } => "type_pasteboard",
            PhysicalInputCommand::TypeText { .. } => "type_ascii",
            PhysicalInputCommand::KeyPress { .. } => "key_press",
            PhysicalInputCommand::Button { .. } => "button",
            PhysicalInputCommand::LaunchApp { .. } => "launch_app",
            PhysicalInputCommand::AxPress { .. } => "ax_press",
        };
        self.state
            .lock()
            .unwrap()
            .calls
            .push(BackendCall::SendInput {
                udid: udid.into(),
                kind: kind.into(),
            });
        Ok(())
    }

    async fn launch_app(
        &self,
        udid: &str,
        bundle_id: &str,
        _control_epoch: u64,
    ) -> Result<(), PhysicalIosError> {
        self.state
            .lock()
            .unwrap()
            .calls
            .push(BackendCall::LaunchApp {
                udid: udid.into(),
                bundle_id: bundle_id.into(),
            });
        Ok(())
    }

    async fn revoke_control(&self, udid: &str, epoch: u64) -> Result<(), PhysicalIosError> {
        let (entered, release, observed) = {
            let mut s = self.state.lock().unwrap();
            s.calls.push(BackendCall::RevokeControl {
                udid: udid.into(),
                epoch,
            });
            let hold = s.revoke_hold_udid.as_deref() == Some(udid);
            let observed = if s.revoke_observed_udid.as_deref() == Some(udid) {
                s.revoke_observed_notify.clone()
            } else {
                None
            };
            (
                hold.then(|| s.revoke_entered.clone()).flatten(),
                hold.then(|| s.revoke_release.clone()).flatten(),
                observed,
            )
        };
        if let Some(n) = observed {
            n.notify_one();
        }
        if let Some(n) = entered {
            n.notify_one();
        }
        if let Some(n) = release {
            n.notified().await;
        }
        match self.state.lock().unwrap().revoke_error.clone() {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    async fn ax_elements(&self, _udid: &str) -> Result<Value, PhysicalIosError> {
        Ok(json!({ "elements": [] }))
    }

    async fn release_hid(&self, udid: &str) -> Result<(), PhysicalIosError> {
        self.state
            .lock()
            .unwrap()
            .calls
            .push(BackendCall::ReleaseHid(udid.into()));
        Ok(())
    }

    async fn stop_media_stream(&self, udid: &str, stop_all: bool) -> Result<(), PhysicalIosError> {
        let (delay, err) = {
            let mut s = self.state.lock().unwrap();
            s.calls.push(BackendCall::StopMediaStream {
                udid: udid.into(),
                stop_all,
            });
            (s.stop_media_delay, s.stop_media_error.clone())
        };
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        match err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    async fn close_tunnel(&self, udid: &str) -> Result<(), PhysicalIosError> {
        self.state
            .lock()
            .unwrap()
            .calls
            .push(BackendCall::CloseTunnel(udid.into()));
        Ok(())
    }

    async fn stop_sidecar(&self) -> Result<(), PhysicalIosError> {
        self.state
            .lock()
            .unwrap()
            .calls
            .push(BackendCall::StopSidecar);
        Ok(())
    }

    async fn stream_ws_endpoint(&self, _udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        Ok(SidecarWsEndpoint {
            url: self.state.lock().unwrap().stream_ws_url.clone(),
            bearer_token: "sidecar-secret".into(),
            wifi_host: Some("192.168.1.42".into()),
            tailnet_port: None,
        })
    }

    async fn stream_ws_endpoint_for_format(
        &self,
        udid: &str,
        format: &'static str,
    ) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        self.state.lock().unwrap().stream_formats.push(format);
        self.stream_ws_endpoint(udid).await
    }

    async fn set_keep_awake(&self, udid: &str, enabled: bool) -> Result<bool, PhysicalIosError> {
        let mut s = self.state.lock().unwrap();
        s.keep_awake_calls.push((udid.into(), enabled));
        Ok(enabled && s.keep_awake_ok)
    }

    async fn input_ws_endpoint(&self, udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        Ok(SidecarWsEndpoint {
            url: format!("ws://127.0.0.1:1/devices/{udid}/input"),
            bearer_token: "sidecar-secret".into(),
            wifi_host: Some("192.168.1.42".into()),
            tailnet_port: None,
        })
    }
}

const UDID: &str = "00008140-001A2B3C4D5E6F7A";
const IPAD: &str = "00008140-IPAD166000000001";
const SIM: &str = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
const UI: &str = "ui-secret";

struct Fixture {
    _dir: tempfile::TempDir,
    service: Arc<DeviceService>,
    backend: Arc<FakePhysicalIosBackend>,
    factory_calls: Arc<AtomicUsize>,
    base: String,
    server: tokio::task::JoinHandle<()>,
    client: reqwest::Client,
}

impl Fixture {
    async fn new(ui_token: &str) -> Self {
        Self::with_host(
            ui_token,
            FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "Simulator").booted()]),
        )
        .await
    }
    async fn with_host(ui_token: &str, host: Arc<FakeDeviceHost>) -> Self {
        Self::with_host_and_dir(ui_token, host, tempfile::tempdir().unwrap()).await
    }
    /// The phone starts read-only (USB control default off): tests of a person's grant and revoke.
    async fn read_only(ui_token: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        usb_control_default_off(dir.path());
        Self::with_host_and_dir(
            ui_token,
            FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "Simulator").booted()]),
            dir,
        )
        .await
    }
    async fn with_host_and_dir(
        ui_token: &str,
        host: Arc<FakeDeviceHost>,
        dir: tempfile::TempDir,
    ) -> Self {
        let backend = FakePhysicalIosBackend::new();
        let factory_calls = Arc::new(AtomicUsize::new(0));
        let factory: PhysicalIosFactory = {
            let backend = backend.clone();
            let calls = factory_calls.clone();
            Arc::new(move || {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(Arc::new(PhysicalIosService::new(backend.clone())))
            })
        };
        let service = DeviceService::with_host_and_physical_ios(
            dir.path().to_path_buf(),
            ui_token.into(),
            host,
            DeviceIdleConfig::default(),
            factory,
        );
        let (addr, server) =
            proxy_tests::spawn_router(proxy::router(service.clone(), proxy_tests::test_guard()))
                .await;
        Self {
            _dir: dir,
            service,
            backend,
            factory_calls,
            base: format!("http://{addr}"),
            server,
            client: reqwest::Client::builder().no_proxy().build().unwrap(),
        }
    }
    fn physical(&self, action: &str) -> String {
        format!("{}/api/device/physical-ios/{UDID}/{action}", self.base)
    }
    async fn post(&self, url: &str, token: &str, body: Value) -> reqwest::Response {
        self.client
            .post(url)
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .unwrap()
    }
    async fn finish(self) {
        self.service.shutdown_all().await;
        self.server.abort();
    }
}

async fn expect_code(response: reqwest::Response, status: StatusCode, code: &str) {
    assert_eq!(response.status(), status);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["code"], code);
}

#[tokio::test]
async fn physical_ios_wiring_authentication_and_zero_eager_initialization() {
    let f = Fixture::new(UI).await;
    // Device support is on by default but lazy: a fresh service is Idle and has built no physical-iOS service.
    assert_eq!(
        f.service.state().await.host_status,
        super::DeviceHostStatus::Idle
    );
    assert_eq!(f.factory_calls.load(Ordering::SeqCst), 0);
    disable_device_support(&f.service).await;
    let devices = format!("{}/api/device/physical-ios/devices", f.base);
    let response = f.client.get(&devices).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(
        response.headers()["cache-control"]
            .to_str()
            .unwrap()
            .contains("no-store")
    );
    assert!(
        response.headers()["pragma"]
            .to_str()
            .unwrap()
            .contains("no-cache")
    );
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert_eq!(
        f.client
            .get(format!("{}/api/device/state", f.base))
            .bearer_auth(UI)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        f.post(
            &format!("{}/api/device/list", f.base),
            UI,
            json!({"inspectOnly":true})
        )
        .await
        .status(),
        StatusCode::OK
    );
    expect_code(
        f.client.get(&devices).bearer_auth(UI).send().await.unwrap(),
        StatusCode::SERVICE_UNAVAILABLE,
        "sidecar_unavailable",
    )
    .await;
    for (origin, status) in [
        ("goat2://app", StatusCode::NO_CONTENT),
        ("https://evil.example", StatusCode::FORBIDDEN),
    ] {
        let response = f
            .client
            .request(reqwest::Method::OPTIONS, f.physical("resume"))
            .header("Origin", origin)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), status);
    }
    f.service.shutdown_all().await;
    assert_eq!(f.factory_calls.load(Ordering::SeqCst), 0);
    assert!(f.backend.calls().is_empty());
    f.server.abort();

    let empty = Fixture::new("").await;
    let response = empty
        .client
        .get(format!("{}/api/device/physical-ios/devices", empty.base))
        .header("Authorization", "Bearer ")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    empty.finish().await;
}

#[tokio::test]
async fn physical_ios_wiring_agent_access_control_and_project_revocation() {
    let f = Fixture::read_only(UI).await;
    enable_device_support(&f.service, true).await;
    let agent = f
        .service
        .issue_physical_ios_agent_token(Some("proj-a"))
        .unwrap();
    assert_eq!(agent.len(), 64);
    assert_ne!(agent, UI);
    assert_eq!(
        agent,
        f.service
            .issue_physical_ios_agent_token(Some("proj-a"))
            .unwrap()
    );
    let devices = format!("{}/api/device/physical-ios/devices", f.base);
    assert_eq!(
        f.client
            .get(&devices)
            .bearer_auth(&agent)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let observe = json!({"includeImage":false,"includeGrid":false,"includeOcr":false,"includeAx":false,"axIncludeFrames":false});
    assert_eq!(
        f.post(&f.physical("observe"), &agent, observe)
            .await
            .status(),
        StatusCode::OK
    );
    let action = json!({"command":{"type":"tap","x":0.5,"y":0.5}});
    expect_code(
        f.post(&f.physical("act"), &agent, action.clone()).await,
        StatusCode::FORBIDDEN,
        "control_disabled",
    )
    .await;
    for (path, body) in [
        ("resume", json!({})),
        ("control-mode", json!({"allowControl":true})),
    ] {
        expect_code(
            f.post(&f.physical(path), &agent, body).await,
            StatusCode::FORBIDDEN,
            "operator_only",
        )
        .await;
    }
    assert_eq!(
        f.post(
            &f.physical("control-mode"),
            UI,
            json!({"allowControl":true})
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert_eq!(
        f.post(&f.physical("act"), &agent, action).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        f.post(&f.physical("pause"), &agent, json!({}))
            .await
            .status(),
        StatusCode::OK
    );
    expect_code(
        f.post(&f.physical("resume"), &agent, json!({})).await,
        StatusCode::FORBIDDEN,
        "operator_only",
    )
    .await;
    assert_eq!(
        f.post(&f.physical("resume"), UI, json!({})).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        f.post(
            &format!("{}/api/device/configure", f.base),
            UI,
            json!({"projectAgentAccess":{"proj-a":false}})
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert_eq!(
        f.client
            .get(&devices)
            .bearer_auth(&agent)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    f.finish().await;
}

#[tokio::test]
async fn physical_ios_wiring_shared_ticket_permissions_and_stream_revocation() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    let ticket: Value = f
        .client
        .post(format!("{}/api/device-hub/ticket", f.base))
        .bearer_auth(UI)
        .header("Origin", "goat2://app")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ticket = ticket["ticket"].as_str().unwrap();
    let screenshot = format!("{}?wsTicket={ticket}", f.physical("screenshot"));
    let response = f.client.get(&screenshot).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "image/png");
    assert_eq!(&response.bytes().await.unwrap()[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(
        f.client
            .get(&screenshot)
            .bearer_auth("invalid")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    for action in ["resume", "control-mode", "act"] {
        let response = f
            .client
            .post(format!("{}?wsTicket={ticket}", f.physical(action)))
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{action}");
    }
    assert_eq!(
        f.client
            .get(format!(
                "{}/api/device/physical-ios/devices?wsTicket={ticket}",
                f.base
            ))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    let (connected_tx, connected_rx) = tokio::sync::oneshot::channel();
    let upstream_task = tokio::spawn(async move {
        let (stream, _) = upstream.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        connected_tx.send(()).unwrap();
        while ws.next().await.is_some() {}
    });
    f.backend.state.lock().unwrap().stream_ws_url = format!("ws://{upstream_addr}/stream");
    let url =
        format!("{}?wsTicket={ticket}", f.physical("stream.hevc")).replacen("http://", "ws://", 1);
    let missing_origin = tokio_tungstenite::connect_async(url.as_str())
        .await
        .unwrap_err();
    assert!(missing_origin.to_string().contains("401"));
    let mut request = url.into_client_request().unwrap();
    request
        .headers_mut()
        .insert("Origin", "goat2://app".parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), connected_rx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        f.post(
            &format!("{}/api/device/configure", f.base),
            UI,
            json!({"enabled":false})
        )
        .await
        .status(),
        StatusCode::OK
    );
    let closed = tokio::time::timeout(Duration::from_secs(2), ws.next()).await;
    assert!(matches!(
        closed,
        Ok(None) | Ok(Some(Ok(Message::Close(_)))) | Ok(Some(Err(_)))
    ));
    assert_eq!(
        f.client.get(&screenshot).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    upstream_task.abort();
    f.finish().await;
}

#[tokio::test]
async fn physical_ios_wiring_lifecycle_generations_and_shutdown() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, false).await;
    let devices = format!("{}/api/device/physical-ios/devices", f.base);
    assert_eq!(
        f.client
            .get(&devices)
            .bearer_auth(UI)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(f.factory_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        f.post(
            &format!("{}/api/device/configure", f.base),
            UI,
            json!({"enabled":false})
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert_eq!(
        f.backend
            .calls()
            .iter()
            .filter(|c| **c == BackendCall::StopSidecar)
            .count(),
        1
    );
    expect_code(
        f.client.get(&devices).bearer_auth(UI).send().await.unwrap(),
        StatusCode::SERVICE_UNAVAILABLE,
        "sidecar_unavailable",
    )
    .await;
    assert_eq!(
        f.post(
            &format!("{}/api/device/configure", f.base),
            UI,
            json!({"enabled":true})
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert_eq!(
        f.client
            .get(&devices)
            .bearer_auth(UI)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(f.factory_calls.load(Ordering::SeqCst), 2);
    f.service.shutdown_all().await;
    assert_eq!(
        f.backend
            .calls()
            .iter()
            .filter(|c| **c == BackendCall::StopSidecar)
            .count(),
        2
    );
    expect_code(
        f.client.get(&devices).bearer_auth(UI).send().await.unwrap(),
        StatusCode::SERVICE_UNAVAILABLE,
        "sidecar_unavailable",
    )
    .await;
    assert_eq!(f.factory_calls.load(Ordering::SeqCst), 2);
    f.server.abort();
}

#[tokio::test]
async fn physical_ios_wiring_lists_devices_and_rejects_simulator_operations() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, false).await;
    let response = f
        .client
        .get(format!("{}/api/device/physical-ios/devices", f.base))
        .bearer_auth(UI)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    for response in [
        f.client
            .get(format!("{}/api/device/state", f.base))
            .bearer_auth(UI)
            .send()
            .await
            .unwrap(),
        f.post(&format!("{}/api/device/list", f.base), UI, json!({}))
            .await,
    ] {
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value = response.json().await.unwrap();
        let devices = body["devices"].as_array().unwrap();
        assert!(
            devices
                .iter()
                .any(|d| d["id"] == SIM && d["physical"] == false)
        );
        for id in [UDID, IPAD] {
            let matching: Vec<_> = devices.iter().filter(|d| d["id"] == id).collect();
            assert_eq!(matching.len(), 1);
            let d = matching[0];
            assert_eq!(d["hostId"], "local");
            assert_eq!(d["platform"], "ios");
            assert_eq!(d["physical"], true);
            assert_eq!(d["booted"], true);
        }
    }
    for operation in ["shutdown", "erase"] {
        let response = f
            .post(
                &format!("{}/api/device/{operation}", f.base),
                UI,
                json!({"deviceId":UDID}),
            )
            .await;
        assert!(
            !response.status().is_success(),
            "{operation} must reject a physical device"
        );
    }
    f.finish().await;
}

#[tokio::test]
async fn physical_ios_wiring_wifi_pairing_validates_lan_and_persists_host() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    let agent = f
        .service
        .issue_physical_ios_agent_token(Some("proj-a"))
        .unwrap();
    assert_eq!(
        f.post(
            &f.physical("pair-wifi"),
            &agent,
            json!({"wifiHost":"192.168.1.42"})
        )
        .await
        .status(),
        StatusCode::OK
    );
    assert!(f.backend.calls().contains(&BackendCall::PairWifi {
        udid: UDID.into(),
        wifi_host: Some("192.168.1.42".into())
    }));
    let response: Value = f
        .client
        .get(format!("{}/api/device/physical-ios/devices", f.base))
        .bearer_auth(&agent)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let device = response["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["udid"] == UDID)
        .unwrap();
    assert_eq!(device["wifiHost"], "192.168.1.42");
    let response = f
        .post(
            &f.physical("pair-wifi"),
            &agent,
            json!({"wifiHost":"100.64.1.10"}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["code"], "remote_vpn_blocked");
    assert!(body["message"].as_str().unwrap().contains("Pen 2"));
    f.finish().await;
}

#[tokio::test]
async fn physical_ios_wiring_lists_without_simulator_availability() {
    use super::host::DeviceHost;
    let host = FakeDeviceHost::without_ios();
    assert!(
        !host
            .platform_availability(super::DevicePlatform::Ios)
            .available
    );
    let f = Fixture::with_host(UI, host).await;
    let configured = f
        .post(
            &format!("{}/api/device/configure", f.base),
            UI,
            json!({"enabled": true}),
        )
        .await;
    assert_eq!(configured.status(), StatusCode::OK);
    assert!(f.service.is_enabled_and_active());
    let response = f
        .post(&format!("{}/api/device/list", f.base), UI, json!({}))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await.unwrap();
    let devices = body["devices"].as_array().unwrap();
    assert!(
        devices
            .iter()
            .any(|d| d["id"] == UDID && d["physical"] == true && d["hostId"] == "local")
    );
    f.finish().await;
}

#[tokio::test]
async fn physical_ios_wiring_sidecar_scrubs_inherited_host_environment() {
    const CHILD_MARKER: &str = "PHYSICAL_IOS_SCRUB_TEST_CHILD";
    const PYTHON_MARKER: &str = "PHYSICAL_IOS_SCRUB_TEST_PYTHON";
    const SENTINEL: &str = "physical-ios-test-sentinel";
    if std::env::var_os(CHILD_MARKER).is_none() {
        // Like the other live sidecar tests, skip when no Python runs here (for example a Windows
        // machine that has only the Microsoft Store `python.exe` alias). Probe in the parent so a
        // missing Python is a skip and never an opaque failure of the re-executed child. Windows
        // tries the same names as the sidecar installer, which includes the `py` launcher.
        let candidates = if cfg!(windows) {
            ["python", "py"]
        } else {
            ["python3", "python"]
        };
        let mut python = None;
        for name in candidates {
            let mut cmd = tokio::process::Command::new(name);
            goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
            cmd.arg("--version")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            if goat2_engine_api::spawn_guard::tokio_status(&mut cmd)
                .await
                .is_ok_and(|s| s.success())
            {
                python = Some(name);
                break;
            }
        }
        let Some(python) = python else {
            eprintln!(
                "skipped: no runnable Python ({}) found",
                candidates.join(" or ")
            );
            return;
        };
        // Re-exec just this test with artificial host credentials, without mutating the
        // environment shared by other tests or inheriting the live host identity.
        let proof_dir = tempfile::tempdir().unwrap();
        let proof = proof_dir.path().join("completed");
        let test_module = module_path!().split_once("::").unwrap().1;
        let mut child = tokio::process::Command::new(std::env::current_exe().unwrap());
        goat2_engine_api::process::scrub_host_runtime_env(child.as_std_mut());
        child
            .arg("--exact")
            .arg(format!(
                "{}::physical_ios_wiring_sidecar_scrubs_inherited_host_environment",
                test_module
            ))
            .env(CHILD_MARKER, &proof)
            .env(PYTHON_MARKER, python)
            .env("GOAT2_HOST_TOKEN", SENTINEL)
            .env("ELECTRON_RUN_AS_NODE", SENTINEL)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let status = goat2_engine_api::spawn_guard::tokio_status(&mut child)
            .await
            .unwrap();
        assert!(
            status.success(),
            "isolated environment-scrubbing probe failed"
        );
        assert_eq!(std::fs::read(&proof).unwrap(), b"completed");
        return;
    }

    // Verify the controlled parent has both variables so absence in the sidecar is meaningful.
    assert!(
        std::env::var_os("GOAT2_HOST_TOKEN").as_deref() == Some(std::ffi::OsStr::new(SENTINEL)),
        "host-token sentinel missing"
    );
    assert!(
        std::env::var_os("ELECTRON_RUN_AS_NODE").as_deref() == Some(std::ffi::OsStr::new(SENTINEL)),
        "Electron sentinel missing"
    );
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("probe.py");
    let result = dir.path().join("result.json");
    std::fs::write(
        &script,
        r#"
import json, os
with open(os.environ['PHYSICAL_IOS_SCRUB_RESULT'], 'w', encoding='utf-8') as f:
    json.dump([key in os.environ for key in ('GOAT2_HOST_TOKEN', 'ELECTRON_RUN_AS_NODE')], f)
print('{}', flush=True)
"#,
    )
    .unwrap();
    let python = std::env::var(PYTHON_MARKER).expect("parent passes the probed Python");
    let backend = SidecarBackend::new(SidecarConfig {
        data_dir: dir.path().join("sidecar"),
        install_mjpeg_fallback: false,
        python_override: Some(python.into()),
        script_override: Some(script),
        extra_env: vec![(
            "PHYSICAL_IOS_SCRUB_RESULT".into(),
            result.to_string_lossy().into_owned(),
        )],
    })
    .unwrap();
    // The intentionally invalid readiness line ends the child immediately after it writes the probe.
    assert!(matches!(
        backend.list_devices().await,
        Err(PhysicalIosError::SidecarUnavailable(_))
    ));
    let observed: Vec<bool> = serde_json::from_slice(&std::fs::read(result).unwrap()).unwrap();
    assert_eq!(observed, vec![false, false]);
    std::fs::write(
        std::path::PathBuf::from(std::env::var_os(CHILD_MARKER).unwrap()),
        b"completed",
    )
    .unwrap();
}

#[test]
fn physical_ios_usbmuxd_device_list_parsing() {
    use super::parse_usbmuxd_list_has_devices as parse;
    assert!(!parse("<key>DeviceList</key><array/>"));
    assert!(!parse("<key>DeviceList</key><array></array>"));
    assert!(parse("<key>DeviceList</key><array><dict></dict></array>"));
}

#[tokio::test]
async fn physical_ios_agent_token_route_and_inflight_revocation() {
    let f = Fixture::new(UI).await;
    disable_device_support(&f.service).await;
    let token_url = format!("{}/api/device/physical-ios/agent-token", f.base);
    expect_code(
        f.client.post(&token_url).send().await.unwrap(),
        StatusCode::UNAUTHORIZED,
        "unauthorized",
    )
    .await;
    expect_code(
        f.post(&token_url, UI, json!({})).await,
        StatusCode::SERVICE_UNAVAILABLE,
        "sidecar_unavailable",
    )
    .await;
    enable_device_support(&f.service, false).await;
    let calls_disabled_agent = f.factory_calls.load(Ordering::SeqCst);
    expect_code(
        f.post(&token_url, UI, json!({"projectId":"proj-a"})).await,
        StatusCode::FORBIDDEN,
        "forbidden",
    )
    .await;
    assert_eq!(f.factory_calls.load(Ordering::SeqCst), calls_disabled_agent);
    let ticket: Value = f
        .client
        .post(format!("{}/api/device-hub/ticket", f.base))
        .bearer_auth(UI)
        .header("Origin", "goat2://app")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ticket = ticket["ticket"].as_str().unwrap();
    expect_code(
        f.client
            .post(format!("{token_url}?wsTicket={ticket}"))
            .json(&json!({}))
            .send()
            .await
            .unwrap(),
        StatusCode::FORBIDDEN,
        "operator_only",
    )
    .await;
    enable_device_support(&f.service, true).await;
    let calls_before = f.factory_calls.load(Ordering::SeqCst);
    let minted: Value = f
        .post(&token_url, UI, json!({"projectId":"proj-a"}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(minted["ok"], true);
    let token = minted["token"].as_str().unwrap().to_owned();
    assert_eq!(f.factory_calls.load(Ordering::SeqCst), calls_before);
    expect_code(
        f.post(&token_url, &token, json!({})).await,
        StatusCode::FORBIDDEN,
        "operator_only",
    )
    .await;
    assert_eq!(
        f.post(
            &f.physical("control-mode"),
            UI,
            json!({"allowControl":true})
        )
        .await
        .status(),
        StatusCode::OK
    );
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    {
        let mut state = f.backend.state.lock().unwrap();
        state.fg_entered = Some(entered.clone());
        state.fg_release = Some(release.clone());
    }
    let client = f.client.clone();
    let url = f.physical("act");
    let agent = token.clone();
    let action = tokio::spawn(async move {
        client
            .post(url)
            .bearer_auth(agent)
            .json(&json!({"command":{"type":"tap","x":0.5,"y":0.5}}))
            .send()
            .await
            .unwrap()
    });
    tokio::time::timeout(Duration::from_secs(3), entered.notified())
        .await
        .unwrap();
    assert_eq!(
        f.post(
            &format!("{}/api/device/configure", f.base),
            UI,
            json!({"projectAgentAccess":{"proj-a":false}})
        )
        .await
        .status(),
        StatusCode::OK
    );
    release.notify_one();
    expect_code(
        action.await.unwrap(),
        StatusCode::UNAUTHORIZED,
        "unauthorized",
    )
    .await;
    assert!(
        !f.backend
            .calls()
            .iter()
            .any(|c| matches!(c, BackendCall::SendInput { .. }))
    );
    // Revoking agent access must ALSO fence the sidecar with revoke_control(udid, epoch > 0).
    assert!(
        f.backend
            .calls()
            .iter()
            .any(|c| matches!(c, BackendCall::RevokeControl { udid, epoch } if udid == UDID && *epoch > 0)),
        "revoking agent access must send revoke_control to fence in-flight sidecar HID"
    );
    // Pre-revocation agent_epoch snapshot cannot execute after revocation (closes post-body TOCTOU).
    let phys = f.service.resolve_physical_ios().unwrap();
    let stale_err = phys
        .execute_action_with_agent_epoch(
            UDID,
            "agent:proj-a",
            PhysicalActionRequest {
                command: PhysicalInputCommand::Tap { x: 0.5, y: 0.5 },
                expected_observation_id: None,
                control_lease_id: None,
                call_guard: true,
                banner_guard: true,
                observe_after: false,
                settle_before_observe: false,
                observe_options: None,
                orientation: None,
            },
            0,
        )
        .await
        .unwrap_err();
    assert_eq!(stale_err, PhysicalIosError::Unauthorized);
    // Atomic lease check: stale agent_epoch cannot insert a lease after revocation, leaving device unlocked.
    let stale_lease_err = phys
        .acquire_control_lock_with_agent_epoch(UDID, "agent:proj-a", 10, 0)
        .unwrap_err();
    assert_eq!(stale_lease_err, PhysicalIosError::Unauthorized);
    assert!(phys.acquire_control_lock(UDID, "operator", 10).is_ok());
    assert!(
        !f.backend
            .calls()
            .iter()
            .any(|c| matches!(c, BackendCall::SendInput { .. }))
    );
    expect_code(
        f.post(&f.physical("control-lock"), &token, json!({"ttlSecs":10}))
            .await,
        StatusCode::UNAUTHORIZED,
        "unauthorized",
    )
    .await;
    f.finish().await;
}

#[tokio::test]
async fn physical_ios_old_generation_cannot_record_devices() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    let old = f.service.resolve_physical_ios().unwrap();
    assert_eq!(
        f.post(
            &format!("{}/api/device/configure", f.base),
            UI,
            json!({"enabled":false})
        )
        .await
        .status(),
        StatusCode::OK
    );
    enable_device_support(&f.service, true).await;
    let current = f.service.resolve_physical_ios().unwrap();
    assert!(!Arc::ptr_eq(&old, &current));
    f.service.record_physical_ios_devices(&current, &[]);
    let devices = f.backend.state.lock().unwrap().devices.clone();
    f.service.record_physical_ios_devices(&old, &devices);
    assert!(
        !f.service
            .state()
            .await
            .devices
            .iter()
            .any(|device| device.physical)
    );
    f.finish().await;
}

async fn find_test_python() -> Option<&'static str> {
    for name in ["python3", "python"] {
        let mut cmd = tokio::process::Command::new(name);
        goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
        cmd.arg("--version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if goat2_engine_api::spawn_guard::tokio_status(&mut cmd)
            .await
            .is_ok_and(|s| s.success())
        {
            return Some(name);
        }
    }
    None
}

#[tokio::test]
async fn physical_ios_shutdown_cancels_inflight_sidecar_startup_without_orphan() {
    let Some(python) = find_test_python().await else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("slow_start.py");
    let started_marker = dir.path().join("started.pid");
    std::fs::write(
        &script,
        r#"
import os, time
target = os.environ['PHYSICAL_IOS_START_MARKER']
tmp = target + '.tmp'
with open(tmp, 'w', encoding='utf-8') as f:
    f.write(str(os.getpid()))
    f.flush()
os.replace(tmp, target)
time.sleep(60)
"#,
    )
    .unwrap();
    let backend = Arc::new(
        SidecarBackend::new(SidecarConfig {
            data_dir: dir.path().join("sidecar"),
            install_mjpeg_fallback: false,
            python_override: Some(python.into()),
            script_override: Some(script),
            extra_env: vec![(
                "PHYSICAL_IOS_START_MARKER".into(),
                started_marker.to_string_lossy().into_owned(),
            )],
        })
        .unwrap(),
    );
    let backend_for_post = backend.clone();
    let service = Arc::new(PhysicalIosService::new(backend));
    let svc_for_list = service.clone();
    let list_task = tokio::spawn(async move { svc_for_list.list_devices().await });

    // AGENTS.md fake-child rule: wait up to 10s for the child to prove it started before arming the deadline.
    let wait_start = std::time::Instant::now();
    let child_pid: i32 = loop {
        if let Ok(text) = std::fs::read_to_string(&started_marker)
            && let Ok(pid) = text.trim().parse::<i32>()
        {
            break pid;
        }
        assert!(
            wait_start.elapsed() < Duration::from_secs(10),
            "fake sidecar child did not prove startup within 10s"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    let cancel_start = std::time::Instant::now();
    let report = tokio::time::timeout(Duration::from_secs(5), service.shutdown())
        .await
        .expect("shutdown must cancel in-flight sidecar startup promptly");
    assert!(report.stopped_sidecar);
    let list_result = tokio::time::timeout(Duration::from_secs(5), list_task)
        .await
        .expect("cancelled list_devices task must return promptly")
        .unwrap();
    assert!(matches!(
        list_result,
        Err(PhysicalIosError::SidecarUnavailable(_))
    ));
    assert!(
        cancel_start.elapsed() < Duration::from_secs(5),
        "cancellation took {:?}",
        cancel_start.elapsed()
    );
    #[cfg(unix)]
    {
        // Confirm the cancelled child was killed and reaped (no orphan process left behind).
        let alive = unsafe { libc::kill(child_pid, 0) == 0 };
        assert!(
            !alive,
            "cancelled sidecar child {child_pid} must not survive shutdown"
        );
    }
    #[cfg(not(unix))]
    let _ = child_pid;

    // After permanent shutdown, even a direct straggler backend call must never cold-start a fresh orphan.
    let _ = std::fs::remove_file(&started_marker);
    assert!(matches!(
        backend_for_post.stop_media_stream(UDID, true).await,
        Err(PhysicalIosError::SidecarUnavailable(_))
    ));
    assert!(
        !started_marker.exists(),
        "sealed SidecarBackend must never spawn a new child after shutdown"
    );
}

#[tokio::test]
async fn physical_ios_seal_shutdown_blocks_preempted_spawn_barrier() {
    let Some(python) = find_test_python().await else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("must_not_spawn.py");
    let marker = dir.path().join("spawned.marker");
    std::fs::write(
        &script,
        r#"
import os
with open(os.environ['PHYSICAL_IOS_SPAWN_MARKER'], 'w', encoding='utf-8') as f:
    f.write('spawned')
"#,
    )
    .unwrap();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let backend = Arc::new(
        SidecarBackend::new(SidecarConfig {
            data_dir: dir.path().join("sidecar"),
            install_mjpeg_fallback: false,
            python_override: Some(python.into()),
            script_override: Some(script),
            extra_env: vec![(
                "PHYSICAL_IOS_SPAWN_MARKER".into(),
                marker.to_string_lossy().into_owned(),
            )],
        })
        .unwrap()
        .with_pre_spawn_barrier(entered.clone(), release.clone()),
    );
    let service = Arc::new(PhysicalIosService::new(backend));
    let svc_for_list = service.clone();
    let list_task = tokio::spawn(async move { svc_for_list.list_devices().await });
    tokio::time::timeout(Duration::from_secs(3), entered.notified())
        .await
        .expect("startup task must reach pre-spawn barrier");
    let shutdown_task = tokio::spawn({
        let service = service.clone();
        async move { service.shutdown().await }
    });
    // Wait until shutdown has sealed the service (revocation channel notifies synchronously after seal_shutdown).
    let mut rev = service.subscribe_revocations();
    if *rev.borrow() == 0 {
        tokio::time::timeout(Duration::from_secs(3), rev.changed())
            .await
            .unwrap()
            .unwrap();
    }
    release.notify_one();
    let list_res = tokio::time::timeout(Duration::from_secs(3), list_task)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        list_res,
        Err(PhysicalIosError::SidecarUnavailable(_))
    ));
    let report = tokio::time::timeout(Duration::from_secs(3), shutdown_task)
        .await
        .unwrap()
        .unwrap();
    assert!(report.stopped_sidecar);
    assert!(
        !marker.exists(),
        "preempted startup task must never spawn after seal_shutdown"
    );
}

#[tokio::test]
async fn physical_ios_agent_revocation_fences_second_device_while_first_revoke_blocks() {
    const SECOND_UDID: &str = "00008140-001B2C3D4E5F6A7B";
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    for udid in [UDID, SECOND_UDID] {
        assert_eq!(
            f.post(
                &format!("{}/api/device/physical-ios/{udid}/control-mode", f.base),
                UI,
                json!({"allowControl": true}),
            )
            .await
            .status(),
            StatusCode::OK
        );
    }
    let first_entered = Arc::new(tokio::sync::Notify::new());
    let first_release = Arc::new(tokio::sync::Notify::new());
    let second_fenced = Arc::new(tokio::sync::Notify::new());
    {
        let mut s = f.backend.state.lock().unwrap();
        s.revoke_hold_udid = Some(UDID.into());
        s.revoke_entered = Some(first_entered.clone());
        s.revoke_release = Some(first_release.clone());
        s.revoke_observed_udid = Some(SECOND_UDID.into());
        s.revoke_observed_notify = Some(second_fenced.clone());
    }
    let client = f.client.clone();
    let cfg_url = format!("{}/api/device/configure", f.base);
    let cfg_task = tokio::spawn(async move {
        client
            .post(cfg_url)
            .bearer_auth(UI)
            .json(&json!({"agentAccessEnabled": false}))
            .send()
            .await
            .unwrap()
    });
    tokio::time::timeout(Duration::from_secs(3), first_entered.notified())
        .await
        .expect("first device revoke must enter");
    // While first device's revoke_control is still held, second device MUST already be fenced concurrently!
    tokio::time::timeout(Duration::from_secs(3), second_fenced.notified())
        .await
        .expect("second device must be fenced concurrently without waiting for first device");
    first_release.notify_one();
    assert_eq!(cfg_task.await.unwrap().status(), StatusCode::OK);
    f.finish().await;
}

/// #5564: a Linux host that cannot reach usbmuxd answers discovery with the unchanged 503 and code
/// plus the fixed usbmuxd step (local route and the remote settings step); any other sidecar failure
/// keeps the generic answer, and neither publishes the internal detail.
#[tokio::test]
async fn physical_ios_discovery_503_names_the_usbmuxd_step_only_when_known() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    let devices = format!("{}/api/device/physical-ios/devices", f.base);

    f.backend.state.lock().unwrap().list_devices_error = Some(PhysicalIosError::NeedsSetup(
        PhysicalIosRecovery::UsbmuxdUnreachable,
    ));
    let response = f.client.get(&devices).bearer_auth(UI).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        response.headers()["cache-control"]
            .to_str()
            .unwrap()
            .contains("no-store")
    );
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["code"], "sidecar_unavailable");
    assert_eq!(body["message"], "Device service unavailable");
    assert_eq!(body["recovery"], "usbmuxd_unreachable");
    assert_eq!(body["hint"], PhysicalIosRecovery::UsbmuxdUnreachable.hint());
    assert!(!body.to_string().contains("/var/run"), "{body}");
    assert_eq!(
        f.service.settings_physical_ios_devices().await.unwrap_err(),
        super::PhysicalIosListError {
            message: "Device service unavailable".into(),
            recovery: Some("usbmuxd_unreachable"),
        }
    );
    assert_eq!(
        f.service
            .settings_physical_ios_devices()
            .await
            .unwrap_err()
            .details(),
        Some(json!({ "recovery": "usbmuxd_unreachable" }))
    );

    f.backend.state.lock().unwrap().list_devices_error =
        Some(PhysicalIosError::SidecarUnavailable(
            "usbmuxd socket /var/run/usbmuxd is unavailable".into(),
        ));
    let response = f.client.get(&devices).bearer_auth(UI).send().await.unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["code"], "sidecar_unavailable");
    assert!(body.get("recovery").is_none(), "{body}");
    assert!(body.get("hint").is_none(), "{body}");
    assert!(!body.to_string().contains("/var/run"), "{body}");
    assert_eq!(
        f.service.settings_physical_ios_devices().await.unwrap_err(),
        super::PhysicalIosListError {
            message: "Device service unavailable".into(),
            recovery: None,
        }
    );
    assert_eq!(
        f.service
            .settings_physical_ios_devices()
            .await
            .unwrap_err()
            .details(),
        None
    );
    f.finish().await;
}

#[tokio::test]
async fn physical_ios_list_devices_error_is_surfaced_in_host_statuses_and_cleared_on_recovery() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    f.backend.state.lock().unwrap().list_devices_error = Some(PhysicalIosError::UpstreamError(
        "Sidecar request failed".into(),
    ));

    let failed = f.service.list(false, None).await.unwrap();
    let entry = failed
        .host_statuses
        .get("physical-ios")
        .expect("physical iOS failure must be recorded in host_statuses");
    assert_eq!(entry.status, super::DeviceHostStatus::Failed);
    let detail = entry
        .detail
        .as_deref()
        .expect("physical iOS failure must carry diagnostic detail");
    assert!(
        detail.contains("Physical iOS"),
        "expected Physical iOS diagnostic, got: {detail}"
    );
    // Local simulator host status stays Ready (not clobbered by physical iOS sidecar error).
    assert_eq!(
        failed
            .host_statuses
            .get(super::LOCAL_DEVICE_HOST_ID)
            .map(|e| e.status),
        Some(super::DeviceHostStatus::Ready)
    );

    // Once physical iOS recovers, the diagnostic entry clears and physical devices appear!
    f.backend.state.lock().unwrap().list_devices_error = None;
    let recovered = f.service.list(false, None).await.unwrap();
    assert!(
        !recovered.host_statuses.contains_key("physical-ios"),
        "recovered physical iOS list should clear stale failure diagnostic"
    );
    assert!(
        recovered.devices.iter().any(|d| d.id == UDID && d.physical),
        "physical iPhone should appear after recovery"
    );
    f.finish().await;
}

#[tokio::test]
async fn device_service_routes_physical_ios_open_screenshot_and_sensitive_policy() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;

    // Default hands-free sensitive-app blocking is false on DeviceService.
    assert!(!f.service.block_sensitive_apps());

    // Open routes physical iOS UDID directly through PhysicalIosService without calling serve-sim.
    let session = f
        .service
        .open(super::DeviceOpenInput {
            thread_id: "thr-phys-open".into(),
            host_id: Some("local".into()),
            device_id: UDID.into(),
            platform: super::DevicePlatform::Ios,
            boot: Some(true),
        })
        .await
        .expect("DeviceService::open should route physical iOS without serve-sim");
    assert_eq!(session.device_id, UDID);
    assert_eq!(session.platform, super::DevicePlatform::Ios);
    assert!(
        f.service
            .state()
            .await
            .sessions
            .iter()
            .any(|s| s.thread_id == "thr-phys-open" && s.device_id == UDID)
    );

    // Screenshot routes physical iOS UDID directly through PhysicalIosService::screenshot_png.
    let shot = f
        .service
        .screenshot(Some("local"), UDID)
        .await
        .expect("DeviceService::screenshot should route physical iOS directly");
    assert_eq!(shot.mime_type, "image/png");
    assert_eq!(shot.width, Some(1170));
    assert_eq!(shot.height, Some(2532));
    assert!(
        f.backend
            .state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|c| matches!(c, BackendCall::Screenshot(id) if id == UDID))
    );

    // Propagates set_block_sensitive_apps live to the underlying PhysicalIosService.
    let phys = f.service.resolve_physical_ios().unwrap();
    assert!(!phys.block_sensitive_apps());
    f.service.set_block_sensitive_apps(true);
    assert!(f.service.block_sensitive_apps());
    assert!(phys.block_sensitive_apps());
    f.service.set_block_sensitive_apps(false);
    assert!(!phys.block_sensitive_apps());

    // HTTP POST /api/device/configure accepts, persists, emits, and forwards blockSensitiveApps.
    let res = f
        .client
        .post(format!("{}/api/device/configure", f.base))
        .bearer_auth(UI)
        .json(&json!({"blockSensitiveApps": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["blockSensitiveApps"], true);
    assert!(f.service.block_sensitive_apps());
    assert!(phys.block_sensitive_apps());

    let res_off = f
        .client
        .post(format!("{}/api/device/configure", f.base))
        .bearer_auth(UI)
        .json(&json!({"blockSensitiveApps": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(res_off.status(), StatusCode::OK);
    let body_off: Value = res_off.json().await.unwrap();
    assert_eq!(body_off["blockSensitiveApps"], false);
    assert!(!f.service.block_sensitive_apps());
    assert!(!phys.block_sensitive_apps());

    f.finish().await;
}

#[tokio::test]
async fn physical_ios_policy_sse_sync_wait_auth_pair_wifi_off_and_agent_target_routing() {
    let f = Fixture::read_only(UI).await;
    enable_device_support(&f.service, true).await;
    let _ = f.service.list(false, None).await.unwrap();

    // Control-mode, pause, and resume immediately sync DeviceServiceState & broadcast SSE.
    let mut rx = f.service.subscribe();
    let res = f
        .client
        .post(format!(
            "{}/api/device/physical-ios/{UDID}/control-mode",
            f.base
        ))
        .bearer_auth(UI)
        .json(&json!({"allowControl": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let sse_ctrl = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("SSE broadcast on control-mode")
        .unwrap();
    assert_eq!(
        sse_ctrl
            .devices
            .iter()
            .find(|d| d.id == UDID)
            .and_then(|d| d.allow_control),
        Some(true)
    );

    let res = f
        .client
        .post(format!("{}/api/device/physical-ios/{UDID}/pause", f.base))
        .bearer_auth(UI)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let sse_pause = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("SSE broadcast on pause")
        .unwrap();
    assert_eq!(
        sse_pause
            .devices
            .iter()
            .find(|d| d.id == UDID)
            .and_then(|d| d.paused),
        Some(true)
    );

    // wait_auth propagates via SSE, survives list refresh, and clears on resume.
    f.service.set_physical_ios_wait_auth(
        UDID,
        Some(super::DeviceWaitAuth {
            reason: "Face ID required".into(),
            thread_id: Some("thr-auth".into()),
            generation: 0,
        }),
    );
    let sse_wait = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("SSE broadcast on wait_auth")
        .unwrap();
    assert_eq!(
        sse_wait
            .devices
            .iter()
            .find(|d| d.id == UDID)
            .and_then(|d| d.wait_auth.as_ref())
            .map(|w| w.reason.as_str()),
        Some("Face ID required")
    );
    let refreshed = f.service.list(false, None).await.unwrap();
    assert_eq!(
        refreshed
            .devices
            .iter()
            .find(|d| d.id == UDID)
            .and_then(|d| d.wait_auth.as_ref())
            .map(|w| w.reason.as_str()),
        Some("Face ID required")
    );

    let res = f
        .client
        .post(format!("{}/api/device/physical-ios/{UDID}/resume", f.base))
        .bearer_auth(UI)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let post_resume = f.service.state().await;
    let dev = post_resume.devices.iter().find(|d| d.id == UDID).unwrap();
    assert_eq!(dev.paused, Some(false));
    assert_eq!(dev.wait_auth, None);

    // pair-wifi with enabled: false does NOT invoke pair_wifi_with_host.
    f.backend.state.lock().unwrap().calls.clear();
    let res = f
        .client
        .post(format!(
            "{}/api/device/physical-ios/{UDID}/pair-wifi",
            f.base
        ))
        .bearer_auth(UI)
        .json(&json!({"enabled": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["paired"], false);
    assert_eq!(body["enabled"], false);
    assert!(
        !f.backend
            .state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|c| matches!(c, BackendCall::PairWifi { .. }))
    );

    // DeviceService::agent_target routes physical iOS directly without simulator daemon,
    // writes a 0600 scoped credential file, and verifies the issued bearer token.
    let target_info = f
        .service
        .agent_target(
            "thr-phys-mcp",
            "local",
            UDID,
            super::DevicePlatform::Ios,
            None,
        )
        .await
        .expect("agent_target must route physical iOS without simulator daemon");
    assert_eq!(target_info.command, "physical-ios-bridge");
    assert!(target_info.target_args.contains(&"--physical".to_owned()));
    assert!(
        target_info
            .quick_start
            .contains("/api/device/physical-ios/")
    );
    assert!(
        target_info
            .quick_start
            .contains(r#"{"command": {"type": "launchApp", "bundleId": "com.apple.Preferences"}}"#),
        "physical-ios quick_start must show exact /act {{\"command\": ...}} wrapper shape"
    );
    let cfg_idx = target_info
        .target_args
        .iter()
        .position(|a| a == "--config")
        .expect("--config flag present");
    let cfg_path = &target_info.target_args[cfg_idx + 1];
    let cfg_json: Value =
        serde_json::from_str(&std::fs::read_to_string(cfg_path).unwrap()).unwrap();
    let token = cfg_json["bearerToken"].as_str().unwrap();
    assert!(!target_info.quick_start.contains(token));
    assert_eq!(
        f.service.verify_physical_ios_agent_token(token).as_deref(),
        Some("agent:default")
    );

    f.finish().await;
}

#[tokio::test]
async fn physical_ios_agent_config_includes_base_url_when_known_and_redacts_token() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    let _ = f.service.list(false, None).await.unwrap();

    // 1. Explicit local host URL set on DeviceService -> written as `baseUrl` alongside `basePath`.
    f.service.set_local_host_base_url("http://127.0.0.1:41234/");
    let target_explicit = f
        .service
        .agent_target(
            "thr-phys-baseurl-explicit",
            "local",
            UDID,
            super::DevicePlatform::Ios,
            None,
        )
        .await
        .expect("agent_target with explicit local host baseUrl");
    let cfg_idx = target_explicit
        .target_args
        .iter()
        .position(|a| a == "--config")
        .expect("--config flag present");
    let cfg_json: Value = serde_json::from_str(
        &std::fs::read_to_string(&target_explicit.target_args[cfg_idx + 1]).unwrap(),
    )
    .unwrap();
    assert_eq!(
        cfg_json["baseUrl"].as_str(),
        Some("http://127.0.0.1:41234"),
        "expected normalized baseUrl without trailing slash"
    );
    assert_eq!(
        cfg_json["basePath"].as_str(),
        Some(format!("/api/device/physical-ios/{UDID}").as_str())
    );
    let token_explicit = cfg_json["bearerToken"].as_str().unwrap();
    assert!(
        !target_explicit.quick_start.contains(token_explicit),
        "quick_start must never leak bearerToken"
    );
    assert!(
        target_explicit
            .quick_start
            .contains("http://127.0.0.1:41234"),
        "quick_start should surface local host baseUrl when known"
    );

    // 2. Fallback to `<data_dir>/host.json` when explicit local host URL is unset.
    let f2 = Fixture::new(UI).await;
    std::fs::write(
        f2._dir.path().join("host.json"),
        serde_json::json!({ "port": 45678, "token": "do-not-leak-host-token" }).to_string(),
    )
    .unwrap();
    enable_device_support(&f2.service, true).await;
    let _ = f2.service.list(false, None).await.unwrap();
    let target_host_json = f2
        .service
        .agent_target(
            "thr-phys-baseurl-hostjson",
            "local",
            UDID,
            super::DevicePlatform::Ios,
            None,
        )
        .await
        .expect("agent_target falling back to data_dir/host.json");
    let cfg_idx2 = target_host_json
        .target_args
        .iter()
        .position(|a| a == "--config")
        .expect("--config flag present");
    let cfg_json2: Value = serde_json::from_str(
        &std::fs::read_to_string(&target_host_json.target_args[cfg_idx2 + 1]).unwrap(),
    )
    .unwrap();
    assert_eq!(
        cfg_json2["baseUrl"].as_str(),
        Some("http://127.0.0.1:45678"),
        "expected baseUrl resolved from <data_dir>/host.json"
    );
    assert_ne!(
        cfg_json2["bearerToken"].as_str(),
        Some("do-not-leak-host-token"),
        "agent config must use scoped agent token, never host UI token"
    );

    f.finish().await;
    f2.finish().await;
}

/// D1: an unplugged iPhone's session ends after two complete listings without it, and its credentials go with it.
#[tokio::test]
async fn an_unplugged_iphone_ends_its_session_and_credentials_after_two_complete_listings() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    f.service
        .open(super::DeviceOpenInput {
            host_id: Some("local".into()),
            thread_id: "thr-unplugged".into(),
            device_id: UDID.into(),
            platform: super::DevicePlatform::Ios,
            boot: None,
        })
        .await
        .expect("open physical iOS session");
    f.service
        .agent_target(
            "thr-unplugged",
            "local",
            UDID,
            super::DevicePlatform::Ios,
            None,
        )
        .await
        .expect("agent_target for physical iOS");
    let [config, _] =
        super::physical_ios_agent_config_paths(f._dir.path(), "thr-unplugged", "local", UDID);
    assert!(config.exists());
    let open = |f: &Fixture| f.service.inner.lock().unwrap().state.sessions.len();

    f.backend.state.lock().unwrap().devices.clear();
    f.service.list(false, None).await.unwrap();
    assert_eq!(open(&f), 1, "one listing without it is not enough");
    // A discovery that failed says nothing about the phone.
    f.backend.state.lock().unwrap().list_devices_error =
        Some(PhysicalIosError::UpstreamError("down".into()));
    f.service.list(false, None).await.unwrap();
    f.service.list(false, None).await.unwrap();
    assert_eq!(open(&f), 1);
    assert!(config.exists());
    f.backend.state.lock().unwrap().list_devices_error = None;
    f.service.age_absences_for_test();
    f.service.list(false, None).await.unwrap();
    assert_eq!(open(&f), 0);
    assert!(!config.exists(), "the issued credential file is deleted");
    assert!(!f.service.agent_releaser.has_pending());
    f.finish().await;
}

#[tokio::test]
async fn physical_ios_close_and_revocation_clean_up_agent_config_and_pending_releaser() {
    let host = FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "Simulator").booted()]);
    let f = Fixture::with_host(UI, host.clone()).await;
    enable_device_support(&f.service, true).await;
    let _ = f.service.list(false, None).await.unwrap();

    // 1. open -> agent_target -> close must succeed cleanly,
    // leave zero pending agent_releaser entries, and delete the issued credential file.
    f.service
        .open(super::DeviceOpenInput {
            host_id: Some("local".into()),
            thread_id: "thr-phys-close".into(),
            device_id: UDID.into(),
            platform: super::DevicePlatform::Ios,
            boot: None,
        })
        .await
        .expect("open physical iOS session");
    let target_info = f
        .service
        .agent_target(
            "thr-phys-close",
            "local",
            UDID,
            super::DevicePlatform::Ios,
            None,
        )
        .await
        .expect("agent_target for physical iOS");
    let cfg_idx = target_info
        .target_args
        .iter()
        .position(|a| a == "--config")
        .expect("--config flag present");
    let cfg_path = std::path::PathBuf::from(&target_info.target_args[cfg_idx + 1]);
    assert!(cfg_path.exists(), "issued physical iOS config must exist");
    // A build before the rename left the same session's token under its old name.
    let [current, earlier] =
        super::physical_ios_agent_config_paths(f._dir.path(), "thr-phys-close", "local", UDID);
    assert_eq!(current, cfg_path);
    std::fs::write(&earlier, "{}").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "issued config must be mode 0600");
        let dir_mode = std::fs::metadata(cfg_path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700, "config dir must be mode 0700");
    }

    f.service
        .close(super::DeviceCloseInput {
            host_id: Some("local".into()),
            thread_id: "thr-phys-close".into(),
            device_id: Some(UDID.into()),
            shutdown: Some(false),
        })
        .await
        .expect("closing physical iOS session must succeed without simulator daemon");
    assert!(
        !f.service.agent_releaser.has_pending(),
        "physical iOS close must retire agent_releaser pending entry"
    );
    assert!(
        !f.service.has_active_or_pending_session_for(UDID),
        "physical iOS UDID must have no active or pending session after close"
    );
    assert!(
        !cfg_path.exists(),
        "issued physical iOS config file must be deleted on close"
    );
    assert!(
        !earlier.exists(),
        "a config an earlier build left must be deleted on close"
    );

    // After a restart nothing is issued and the phone may be unlisted: the old file alone still
    // marks the session as a physical one.
    let unlisted = super::AgentSessionTarget::new("thr-old", "local", "UNLISTED-UDID");
    assert!(!f.service.is_physical_ios_target(&unlisted, None));
    let [_, old] =
        super::physical_ios_agent_config_paths(f._dir.path(), "thr-old", "local", "UNLISTED-UDID");
    std::fs::write(&old, "{}").unwrap();
    assert!(f.service.is_physical_ios_target(&unlisted, None));
    std::fs::remove_file(&old).unwrap();

    // 2. configure(agent_access_enabled: false) deletes issued physical iOS configs.
    let target_info2 = f
        .service
        .agent_target(
            "thr-phys-revoke",
            "local",
            UDID,
            super::DevicePlatform::Ios,
            None,
        )
        .await
        .unwrap();
    let cfg_idx2 = target_info2
        .target_args
        .iter()
        .position(|a| a == "--config")
        .unwrap();
    let cfg_path2 = std::path::PathBuf::from(&target_info2.target_args[cfg_idx2 + 1]);
    assert!(cfg_path2.exists());
    f.service
        .configure(super::DeviceConfigureInput {
            agent_access_enabled: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        !cfg_path2.exists(),
        "configure(agent_access_enabled: false) must delete physical iOS agent configs"
    );

    // 3. emergency_stop_physical_sessions deletes issued physical iOS configs.
    enable_device_support(&f.service, true).await;
    let _ = f.service.list(false, None).await.unwrap();
    let target_info3 = f
        .service
        .agent_target(
            "thr-phys-estop",
            "local",
            UDID,
            super::DevicePlatform::Ios,
            None,
        )
        .await
        .unwrap();
    let cfg_idx3 = target_info3
        .target_args
        .iter()
        .position(|a| a == "--config")
        .unwrap();
    let cfg_path3 = std::path::PathBuf::from(&target_info3.target_args[cfg_idx3 + 1]);
    assert!(cfg_path3.exists());
    let _ = f.service.emergency_stop_physical_sessions().await;
    assert!(
        !cfg_path3.exists(),
        "emergency_stop_physical_sessions must delete physical iOS agent configs"
    );

    // 4. configure(enabled: false) deletes issued physical iOS configs.
    let target_info4 = f
        .service
        .agent_target(
            "thr-phys-disable",
            "local",
            UDID,
            super::DevicePlatform::Ios,
            None,
        )
        .await
        .unwrap();
    let cfg_idx4 = target_info4
        .target_args
        .iter()
        .position(|a| a == "--config")
        .unwrap();
    let cfg_path4 = std::path::PathBuf::from(&target_info4.target_args[cfg_idx4 + 1]);
    assert!(cfg_path4.exists());
    f.service
        .configure(super::DeviceConfigureInput {
            enabled: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(
        !cfg_path4.exists(),
        "configure(enabled: false) must delete physical iOS agent configs"
    );

    f.finish().await;
}

#[tokio::test]
async fn idle_shutdown_and_emergency_stop_complete_without_spurious_yield() {
    use futures_util::FutureExt;

    let f = Fixture::new(UI).await;
    // Both emergency_stop_physical_sessions() and shutdown_all() must complete on the first poll
    // when idle (no spurious tokio::fs blocking-pool yields that could split computer_use_state
    // watch broadcasts or delay Host::shutdown's first-poll shutting_down fence).
    let halted = f
        .service
        .emergency_stop_physical_sessions()
        .now_or_never()
        .expect("idle emergency_stop_physical_sessions must not yield");
    assert!(halted.is_empty());
    f.service
        .shutdown_all()
        .now_or_never()
        .expect("idle shutdown_all must not yield");
    f.server.abort();
}

fn physical_summary(service: &DeviceService) -> super::DeviceSummary {
    service
        .inner
        .lock()
        .unwrap()
        .state
        .devices
        .iter()
        .find(|d| d.physical && d.id.eq_ignore_ascii_case(UDID))
        .cloned()
        .expect("physical iPhone listed")
}

/// GAP-2: pause, resume and control-mode publish the authoritative policy to /api/device/state
/// and SSE right away (no extra list), including after a partial failure.
#[tokio::test]
async fn physical_ios_policy_changes_publish_to_state_and_events_immediately() {
    let f = Fixture::read_only(UI).await;
    enable_device_support(&f.service, true).await;
    let listed = f
        .client
        .get(format!("{}/api/device/physical-ios/devices", f.base))
        .bearer_auth(UI)
        .send()
        .await
        .unwrap();
    assert_eq!(listed.status(), StatusCode::OK);
    let before = physical_summary(&f.service);
    assert_eq!(
        (before.paused, before.allow_control),
        (Some(false), Some(false))
    );
    let mut events = f.service.subscribe();
    let list_calls = || {
        f.backend
            .calls()
            .iter()
            .filter(|c| matches!(c, BackendCall::ListDevices))
            .count()
    };
    let lists = list_calls();

    let mut expect_event = |paused: bool, allow: bool| {
        let mut seen = false;
        while let Ok(state) = events.try_recv() {
            if state.devices.iter().any(|d| {
                d.physical
                    && d.id.eq_ignore_ascii_case(UDID)
                    && d.paused == Some(paused)
                    && d.allow_control == Some(allow)
            }) {
                seen = true;
            }
        }
        assert!(seen, "SSE carries paused={paused} allowControl={allow}");
    };

    assert_eq!(
        f.post(
            &f.physical("control-mode"),
            UI,
            json!({"allowControl": true})
        )
        .await
        .status(),
        StatusCode::OK
    );
    let s = physical_summary(&f.service);
    assert_eq!((s.paused, s.allow_control), (Some(false), Some(true)));
    expect_event(false, true);

    assert_eq!(
        f.post(&f.physical("pause"), UI, json!({})).await.status(),
        StatusCode::OK
    );
    let state: Value = f
        .client
        .get(format!("{}/api/device/state", f.base))
        .bearer_auth(UI)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let phone = state["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| {
            d["id"]
                .as_str()
                .is_some_and(|id| id.eq_ignore_ascii_case(UDID))
        })
        .unwrap()
        .clone();
    assert_eq!(phone["paused"], true);
    expect_event(true, true);

    assert_eq!(
        f.post(&f.physical("resume"), UI, json!({})).await.status(),
        StatusCode::OK
    );
    assert_eq!(physical_summary(&f.service).paused, Some(false));
    expect_event(false, true);

    // Partial failure: the policy flips to read-only before the sidecar revocation fails.
    f.backend.state.lock().unwrap().revoke_error =
        Some(PhysicalIosError::UpstreamError("revoke failed".into()));
    let response = f
        .post(
            &f.physical("control-mode"),
            UI,
            json!({"allowControl": false}),
        )
        .await;
    assert!(!response.status().is_success());
    assert_eq!(physical_summary(&f.service).allow_control, Some(false));
    expect_event(false, false);
    assert_eq!(list_calls(), lists, "published without re-listing devices");
    f.finish().await;
}

/// GAP-1: `?format=` on the host stream route reaches the sidecar endpoint; invalid is a 400.
#[tokio::test]
async fn physical_ios_stream_format_query_reaches_sidecar_and_bad_format_is_rejected() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    let upstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    let upstream_task = tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = upstream.accept().await else {
                break;
            };
            tokio::spawn(async move {
                if let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await {
                    while ws.next().await.is_some() {}
                }
            });
        }
    });
    f.backend.state.lock().unwrap().stream_ws_url = format!("ws://{upstream_addr}/stream");
    let connect = |query: &'static str| {
        let url = format!("{}{query}", f.physical("stream.hevc")).replacen("http://", "ws://", 1);
        async move {
            let mut request = url.into_client_request().unwrap();
            request
                .headers_mut()
                .insert("Authorization", format!("Bearer {UI}").parse().unwrap());
            request
                .headers_mut()
                .insert("Origin", "goat2://app".parse().unwrap());
            tokio_tungstenite::connect_async(request).await
        }
    };
    let (ws_annexb, _) = connect("?format=annexb").await.unwrap();
    let (ws_default, _) = connect("").await.unwrap();
    let rejected = connect("?format=bogus").await.unwrap_err();
    assert!(rejected.to_string().contains("400"), "{rejected}");
    assert_eq!(
        f.backend.state.lock().unwrap().stream_formats,
        vec!["annexb", "hvcc"]
    );
    assert!(
        f.backend
            .state
            .lock()
            .unwrap()
            .keep_awake_calls
            .contains(&(UDID.to_owned(), true)),
        "a viewer engages keep-awake"
    );
    drop((ws_annexb, ws_default));
    upstream_task.abort();
    f.finish().await;
}

/// R2-A Test #3a: input-ticket requires valid udid (400 if missing/invalid), is 45s single-use
/// and UDID-scoped (second WS or different UDID -> 401), and device disable via both
/// `POST /api/device/configure` and `DeviceService::configure` immediately revokes active WS
/// and refuses unused tickets while keeping read-only wsTicket 403 on `/input` and `resume`.
#[tokio::test]
async fn input_ticket_requires_udid_is_single_use_scoped_and_revoked_on_device_disable() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    assert_eq!(
        f.post(
            &f.physical("control-mode"),
            UI,
            json!({"allowControl": true})
        )
        .await
        .status(),
        StatusCode::OK
    );
    const OTHER_UDID: &str = "00008140-001A2B3C4D5E6F7B";
    assert_eq!(
        f.post(
            &format!(
                "{}/api/device/physical-ios/{OTHER_UDID}/control-mode",
                f.base
            ),
            UI,
            json!({"allowControl": true})
        )
        .await
        .status(),
        StatusCode::OK
    );

    let input_ticket_url = format!("{}/api/device/physical-ios/input-ticket", f.base);

    // 1. Missing body / missing udid / invalid udid -> 400 Bad Request.
    let missing_body = f
        .client
        .post(&input_ticket_url)
        .header("Origin", "goat2://app")
        .bearer_auth(UI)
        .send()
        .await
        .unwrap();
    assert_eq!(missing_body.status(), StatusCode::BAD_REQUEST);

    let missing_udid = f
        .client
        .post(&input_ticket_url)
        .header("Origin", "goat2://app")
        .bearer_auth(UI)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_udid.status(), StatusCode::BAD_REQUEST);

    let invalid_udid = f
        .client
        .post(&input_ticket_url)
        .header("Origin", "goat2://app")
        .bearer_auth(UI)
        .json(&json!({"udid": "../bad-udid!"}))
        .send()
        .await
        .unwrap();
    assert_eq!(invalid_udid.status(), StatusCode::BAD_REQUEST);

    // 2. Valid udid mints a 45s single-use UDID-scoped ticket.
    let mint = |udid: &str| {
        let client = f.client.clone();
        let url = input_ticket_url.clone();
        let udid = udid.to_owned();
        async move {
            let res = client
                .post(&url)
                .header("Origin", "goat2://app")
                .bearer_auth(UI)
                .json(&json!({"udid": udid}))
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            let body: Value = res.json().await.unwrap();
            assert_eq!(body["ok"], true);
            assert_eq!(body["expiresInSecs"].as_u64(), Some(45));
            body["ticket"].as_str().unwrap().to_owned()
        }
    };

    let ticket1 = mint(UDID).await;

    let connect_input = |udid: &str, query_param: &str, ticket: &str| {
        let ws_url = format!(
            "{}/api/device/physical-ios/{udid}/input?{query_param}={ticket}",
            f.base.replacen("http://", "ws://", 1)
        );
        async move {
            let mut req = ws_url.into_client_request().unwrap();
            req.headers_mut()
                .insert("Origin", "goat2://app".parse().unwrap());
            tokio_tungstenite::connect_async(req).await
        }
    };

    // 3. Minted ticket for UDID is REJECTED (401) on a different valid UDID (OTHER_UDID).
    let wrong_udid_err = connect_input(OTHER_UDID, "inputTicket", &ticket1)
        .await
        .unwrap_err();
    assert!(
        wrong_udid_err.to_string().contains("401"),
        "wrong UDID must fail closed with 401, got {wrong_udid_err}"
    );

    // 4. First WS upgrade on matching UDID succeeds; second WS upgrade with same ticket gets 401.
    let (mut ws1, _) = connect_input(UDID, "inputTicket", &ticket1)
        .await
        .expect("first WS upgrade with UDID-bound inputTicket succeeds");
    let reuse_err = connect_input(UDID, "inputTicket", &ticket1)
        .await
        .unwrap_err();
    assert!(
        reuse_err.to_string().contains("401"),
        "reused single-use inputTicket must get 401, got {reuse_err}"
    );

    // 5. Read-only MediaTicket (wsTicket) stays 403 on /input WS and resume.
    let media_res = f
        .client
        .post(format!("{}/api/device-hub/ticket", f.base))
        .header("Origin", "goat2://app")
        .bearer_auth(UI)
        .send()
        .await
        .unwrap();
    assert_eq!(media_res.status(), StatusCode::OK);
    let media_ticket = media_res.json::<Value>().await.unwrap()["ticket"]
        .as_str()
        .unwrap()
        .to_owned();
    let media_ws_err = connect_input(UDID, "wsTicket", &media_ticket)
        .await
        .unwrap_err();
    assert!(
        media_ws_err.to_string().contains("403"),
        "wsTicket must remain 403 on /input WS, got {media_ws_err}"
    );
    let media_resume = f
        .client
        .post(format!("{}?wsTicket={media_ticket}", f.physical("resume")))
        .header("Origin", "goat2://app")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(media_resume.status(), StatusCode::FORBIDDEN);

    // 6. Mint an unused ticket, then disable device support via POST /api/device/configure.
    let unused_ticket_a = mint(UDID).await;
    let disable_res = f
        .client
        .post(format!("{}/api/device/configure", f.base))
        .bearer_auth(UI)
        .json(&json!({"enabled": false}))
        .send()
        .await
        .unwrap();
    assert_eq!(disable_res.status(), StatusCode::OK);

    // Active WS admitted by ticket1 must close immediately on disable!
    let closed1 = tokio::time::timeout(Duration::from_secs(2), ws1.next()).await;
    assert!(
        matches!(
            closed1,
            Ok(None) | Ok(Some(Ok(Message::Close(_)))) | Ok(Some(Err(_)))
        ),
        "post_configure(enabled: false) must tear down active inputTicket WS, got {closed1:?}"
    );

    // Re-enable device support + control mode; unused_ticket_a must STILL be refused (401).
    enable_device_support(&f.service, true).await;
    assert_eq!(
        f.post(
            &f.physical("control-mode"),
            UI,
            json!({"allowControl": true})
        )
        .await
        .status(),
        StatusCode::OK
    );
    let revoked_unused_a = connect_input(UDID, "inputTicket", &unused_ticket_a)
        .await
        .unwrap_err();
    assert!(
        revoked_unused_a.to_string().contains("401"),
        "unused inputTicket minted before post_configure(enabled: false) must be 401, got {revoked_unused_a}"
    );

    // 7. Also verify direct DeviceService::configure(enabled: false) revokes via media_revocation_watch.
    let ticket2 = mint(UDID).await;
    let unused_ticket_b = mint(UDID).await;
    let (mut ws2, _) = connect_input(UDID, "inputTicket", &ticket2)
        .await
        .expect("fresh inputTicket connects after re-enable");
    f.service
        .configure(super::DeviceConfigureInput {
            enabled: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
    let closed2 = tokio::time::timeout(Duration::from_secs(2), ws2.next()).await;
    assert!(
        matches!(
            closed2,
            Ok(None) | Ok(Some(Ok(Message::Close(_)))) | Ok(Some(Err(_)))
        ),
        "DeviceService disable must tear down active inputTicket WS, got {closed2:?}"
    );
    enable_device_support(&f.service, true).await;
    assert_eq!(
        f.post(
            &f.physical("control-mode"),
            UI,
            json!({"allowControl": true})
        )
        .await
        .status(),
        StatusCode::OK
    );
    let revoked_unused_b = connect_input(UDID, "inputTicket", &unused_ticket_b)
        .await
        .unwrap_err();
    assert!(
        revoked_unused_b.to_string().contains("401"),
        "unused inputTicket minted before DeviceService disable must be 401, got {revoked_unused_b}"
    );

    f.finish().await;
}

#[tokio::test]
async fn phone_relay_local_act_uses_the_authenticated_principal_on_a_locked_phone() {
    let f = Fixture::read_only(UI).await;
    enable_device_support(&f.service, true).await;
    let agent = f
        .service
        .issue_physical_ios_agent_token(Some("proj-a"))
        .unwrap();
    f.service
        .settings_physical_ios_control_mode(UDID, true)
        .await
        .unwrap();
    f.backend.state.lock().unwrap().foreground.locked = true;
    let act = f.physical("act");
    let tap = json!({"command":{"type":"tap","x":0.5,"y":0.5}});
    expect_code(
        f.post(&act, &agent, tap.clone()).await,
        StatusCode::CONFLICT,
        "device_locked",
    )
    .await;
    assert_eq!(f.post(&act, UI, tap.clone()).await.status(), StatusCode::OK);
    f.backend
        .state
        .lock()
        .unwrap()
        .foreground
        .incoming_call_detected = true;
    // The person may answer or decline a call (or finish a verification call); agents may not.
    let tap = json!({"command":{"type":"tap","x":0.5,"y":0.5}});
    expect_code(
        f.post(&act, &agent, tap.clone()).await,
        StatusCode::CONFLICT,
        "device_locked",
    )
    .await;
    f.backend.state.lock().unwrap().foreground.locked = false;
    expect_code(
        f.post(&act, &agent, tap.clone()).await,
        StatusCode::CONFLICT,
        "incoming_call_active",
    )
    .await;
    assert_eq!(f.post(&act, UI, tap).await.status(), StatusCode::OK);
    assert_eq!(
        f.backend
            .calls()
            .iter()
            .filter(|call| matches!(call, BackendCall::SendInput { .. }))
            .count(),
        2
    );
    f.finish().await;
}

/// A physical iPhone can return lock-screen pixels, or report a capture refusal from the device.
#[tokio::test]
async fn phone_relay_shows_a_locked_iphone_and_relays_its_input() {
    use goat2_contracts::PhoneRelayInput;
    let f = Fixture::read_only(UI).await;
    enable_device_support(&f.service, false).await;
    f.backend.state.lock().unwrap().screenshot_bytes =
        Some(super::test_support::real_png(30, 60, "lock-screen-note"));
    let frame = f
        .service
        .relay_phone_frame(Some("local"), UDID)
        .await
        .unwrap();
    assert!(!frame.secure_screen, "{frame:?}");
    let image = frame.frame.expect("pixels of an unlocked iPhone");
    assert_eq!((image.width, image.height), (30, 60));
    assert_eq!(image.mime_type, "image/jpeg");
    for (err, reason) in [
        (PhysicalIosError::DeviceLocked, "device_locked"),
        (PhysicalIosError::LockStateUnknown, "secure_state_unknown"),
    ] {
        f.backend.state.lock().unwrap().screenshot_error = Some(err);
        let frame = f
            .service
            .relay_phone_frame(Some("local"), UDID)
            .await
            .unwrap();
        assert!(frame.secure_screen, "{frame:?}");
        assert_eq!(frame.reason.as_deref(), Some(reason));
        assert!(frame.frame.is_none(), "no pixels while {reason}");
    }

    let sent = |f: &Fixture| {
        f.backend
            .calls()
            .into_iter()
            .filter(|c| matches!(c, BackendCall::SendInput { .. }))
            .count()
    };
    let escape = PhoneRelayInput::PressKey {
        key: "Escape".into(),
    };
    // A read-only iPhone (control off) takes no relayed input either.
    let refused = f
        .service
        .relay_phone_input(Some("local"), UDID, &escape)
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "control_disabled", "{refused:?}");
    assert_eq!(sent(&f), 0);
    f.service
        .settings_physical_ios_control_mode(UDID, true)
        .await
        .unwrap();
    let accepted = f
        .service
        .relay_phone_input(Some("local"), UDID, &escape)
        .await
        .unwrap();
    assert_eq!(accepted["accepted"], true);
    assert_eq!(sent(&f), 1, "{:?}", f.backend.calls());
    f.service
        .relay_phone_input(Some("local"), UDID, &PhoneRelayInput::ReleaseHid)
        .await
        .unwrap();
    assert!(
        f.backend
            .calls()
            .contains(&BackendCall::ReleaseHid(UDID.into()))
    );

    {
        let mut state = f.backend.state.lock().unwrap();
        state.screenshot_error = None;
        state.foreground.locked = true;
    }
    let frame = f
        .service
        .relay_phone_frame(Some("local"), UDID)
        .await
        .unwrap();
    assert!(frame.secure_screen);
    assert_eq!(frame.reason.as_deref(), Some("device_locked"));
    assert_eq!(frame.frame.unwrap().width, 30);
    let accepted = f
        .service
        .relay_phone_input(
            Some("local"),
            UDID,
            &PhoneRelayInput::Tap { x: 5000, y: 5000 },
        )
        .await
        .unwrap();
    assert_eq!(accepted["accepted"], true);
    assert_eq!(sent(&f), 2, "{:?}", f.backend.calls());
    f.finish().await;
}

/// Plan 2026-12-09 S12: a USB iPhone is listed with agent control; a person's Disable through the
/// control-mode route is saved, so a restart and rediscovery keep it read-only until the person enables it.
#[tokio::test]
async fn physical_ios_usb_default_and_saved_disable_survive_restart() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    let _ = f.service.list(false, None).await.unwrap();
    assert_eq!(physical_summary(&f.service).allow_control, Some(true));

    let res = f
        .post(
            &f.physical("control-mode"),
            UI,
            json!({"allowControl": false}),
        )
        .await;
    assert_eq!(res.status(), StatusCode::OK);
    let _ = f.service.list(false, None).await.unwrap();
    assert_eq!(physical_summary(&f.service).allow_control, Some(false));

    // Restart: a new device service over the same data folder and phone.
    let data_dir = f._dir.path().to_path_buf();
    let backend = f.backend.clone();
    f.service.shutdown_all().await;
    let factory: PhysicalIosFactory =
        Arc::new(move || Ok(Arc::new(PhysicalIosService::new(backend.clone()))));
    let restarted = DeviceService::with_host_and_physical_ios(
        data_dir,
        UI.into(),
        FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "Simulator").booted()]),
        DeviceIdleConfig::default(),
        factory,
    );
    enable_device_support(&restarted, true).await;
    let _ = restarted.list(false, None).await.unwrap();
    assert_eq!(physical_summary(&restarted).allow_control, Some(false));
    let phys = restarted.resolve_physical_ios().unwrap();
    restarted
        .set_physical_ios_control(&phys, UDID, true)
        .await
        .unwrap();
    let _ = restarted.list(false, None).await.unwrap();
    assert_eq!(physical_summary(&restarted).allow_control, Some(true));
    restarted.shutdown_all().await;
    f.server.abort();
}

/// C-gate R1 #1 (iOS): after a restart a revoked iPhone's Enable whose save fails changes nothing, and
/// discovery meanwhile never grants it.
#[tokio::test]
async fn physical_ios_enable_whose_save_fails_keeps_a_revoked_phone_read_only() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    let _ = f.service.list(false, None).await.unwrap();
    let res = f
        .post(
            &f.physical("control-mode"),
            UI,
            json!({"allowControl": false}),
        )
        .await;
    assert_eq!(res.status(), StatusCode::OK);

    let data_dir = f._dir.path().to_path_buf();
    let backend = f.backend.clone();
    f.service.shutdown_all().await;
    let factory: PhysicalIosFactory =
        Arc::new(move || Ok(Arc::new(PhysicalIosService::new(backend.clone()))));
    let restarted = DeviceService::with_host_and_physical_ios(
        data_dir.clone(),
        UI.into(),
        FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "Simulator").booted()]),
        DeviceIdleConfig::default(),
        factory,
    );
    enable_device_support(&restarted, true).await;
    let config = data_dir.join("device").join("config.json");
    std::fs::remove_file(&config).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    let phys = restarted.resolve_physical_ios().unwrap();
    let err = restarted
        .set_physical_ios_control(&phys, UDID, true)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "settings_failed");
    let _ = restarted.list(false, None).await.unwrap();
    assert_eq!(physical_summary(&restarted).allow_control, Some(false));
    restarted.shutdown_all().await;
    f.server.abort();
}

/// Records a person's live input forwarded to the phone engine; the first report opens an episode.
#[derive(Default)]
struct HumanInputBridge {
    notes: StdMutex<Vec<(String, bool)>>,
}

impl HumanInputBridge {
    fn sink(self: &Arc<Self>) -> super::HumanInputSink {
        let me = self.clone();
        Arc::new(move |device_id: &str, typing: bool| {
            let mut notes = me.notes.lock().unwrap();
            notes.push((device_id.to_owned(), typing));
            notes.len() == 1
        })
    }
}

/// A person's taps and typing on the physical iPhone preview make agent phone mutations yield, and
/// the first tap of the episode lets go of the agent's HID session so the phone's own soft keyboard
/// and AutoFill can come up.
#[tokio::test]
async fn person_input_socket_yields_the_agent_and_releases_hid_after_the_first_tap() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    let bridge = Arc::new(HumanInputBridge::default());
    f.service.attach_human_input_sink(bridge.sink());
    assert_eq!(
        f.post(
            &f.physical("control-mode"),
            UI,
            json!({"allowControl": true})
        )
        .await
        .status(),
        StatusCode::OK
    );
    let ticket = f
        .client
        .post(format!("{}/api/device/physical-ios/input-ticket", f.base))
        .header("Origin", "goat2://app")
        .bearer_auth(UI)
        .json(&json!({"udid": UDID}))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["ticket"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut req = format!(
        "{}/api/device/physical-ios/{UDID}/input?inputTicket={ticket}",
        f.base.replacen("http://", "ws://", 1)
    )
    .into_client_request()
    .unwrap();
    req.headers_mut()
        .insert("Origin", "goat2://app".parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    let mut send = async |frame: Value| {
        use futures_util::SinkExt;
        ws.send(Message::Text(frame.to_string().into()))
            .await
            .unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let Message::Text(text) = reply else {
            panic!("expected a text reply");
        };
        serde_json::from_str::<Value>(&text).unwrap()
    };
    let release_count = |calls: &[BackendCall]| {
        calls
            .iter()
            .filter(|c| matches!(c, BackendCall::ReleaseHid(u) if u == UDID))
            .count()
    };
    for (n, expected_releases) in [(0, 1), (1, 1)] {
        let begin = send(json!({"type": "touchBegin", "contactId": 0, "x": 0.4, "y": 0.5})).await;
        assert_eq!(begin["ok"], true, "tap {n}: {begin}");
        assert_eq!(
            release_count(&f.backend.calls()),
            n,
            "no release before the finger lifts"
        );
        let end = send(json!({"type": "touchEnd", "contactId": 0, "x": 0.4, "y": 0.5})).await;
        assert_eq!(end["ok"], true, "tap {n}: {end}");
        assert_eq!(
            release_count(&f.backend.calls()),
            expected_releases,
            "only the tap that opened the episode releases HID"
        );
    }
    let typed = send(json!({"type": "typeText", "text": "hi"})).await;
    assert!(typed.get("ok").is_some(), "{typed}");
    assert_eq!(
        *bridge.notes.lock().unwrap(),
        vec![
            (UDID.to_owned(), false),
            (UDID.to_owned(), false),
            (UDID.to_owned(), true)
        ]
    );
    f.finish().await;
}

/// #6351: a USB iPad with Developer Mode off is refused by `DeviceService::open` with
/// `developer_mode_disabled` + Settings remediation, never registers a session, and never
/// advertises `allowControl: true`.
#[tokio::test]
async fn device_open_refuses_physical_ipad_with_developer_mode_off() {
    use super::{DeviceOpenInput, DevicePlatform, LOCAL_DEVICE_HOST_ID};

    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    const IPAD_UDID: &str = "00008140-001A2B3C4D5E6F7B";
    {
        let mut st = f.backend.state.lock().unwrap();
        let ipad = st
            .devices
            .iter_mut()
            .find(|d| d.device_class == DeviceClass::Ipad)
            .expect("iPad fixture");
        ipad.udid = IPAD_UDID.into();
        ipad.transport = TransportKind::Usb;
        ipad.developer_mode = Some(false);
    }

    let state = f.service.list(false, None).await.unwrap();
    let listed = state
        .devices
        .iter()
        .find(|d| d.id == IPAD_UDID)
        .expect("listed iPad");
    assert_eq!(listed.allow_control, Some(false));

    let err = f
        .service
        .open(DeviceOpenInput {
            thread_id: "t-ipad-devmode".into(),
            host_id: Some(LOCAL_DEVICE_HOST_ID.into()),
            device_id: IPAD_UDID.into(),
            platform: DevicePlatform::Ios,
            boot: Some(false),
        })
        .await
        .expect_err("open must refuse when Developer Mode is off");
    assert_eq!(err.reason, "developer_mode_disabled");
    assert!(!err.retryable);
    assert!(
        err.message
            .contains("Settings -> Privacy & Security -> Developer Mode"),
        "{}",
        err.message
    );
    assert!(
        f.service
            .sessions_for_thread("t-ipad-devmode")
            .await
            .is_empty(),
        "no session may be registered when Developer Mode is off"
    );
    f.finish().await;
}

/// The cached list can outlive an unplug: opening that phone is refused, and its row leaves the panel.
#[tokio::test]
async fn opening_an_unplugged_phone_is_refused_and_drops_its_row() {
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    f.service.list(false, None).await.unwrap();
    let listed = async || {
        let state = f.service.state().await;
        state.devices.iter().any(|d| d.id == UDID)
    };
    assert!(listed().await);
    f.backend
        .state
        .lock()
        .unwrap()
        .devices
        .retain(|d| d.udid != UDID);
    let err = f
        .service
        .open(super::DeviceOpenInput {
            thread_id: "thr-unplugged".into(),
            host_id: None,
            device_id: UDID.into(),
            platform: super::DevicePlatform::Ios,
            boot: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err.reason, "not_found");
    assert!(!listed().await);
    assert!(
        f.service
            .sessions_for_thread("thr-unplugged")
            .await
            .is_empty()
    );
    f.finish().await;
}

/// While everything is being resumed, the device list is read, and once a person pauses the iPhone
/// again. The old pause ends all the same, and the new one stays (#7070).
#[tokio::test]
async fn resuming_everything_ends_an_old_iphone_pause_and_keeps_a_new_one() {
    /// Lists the devices during the resume of everything, and pauses the iPhone in the first one.
    struct ListsAndPausesOnce {
        service: std::sync::Weak<DeviceService>,
        pauses: AtomicUsize,
    }
    #[async_trait]
    impl crate::device::PhoneEngineBridge for ListsAndPausesOnce {
        fn is_emergency_stopped(&self) -> bool {
            false
        }
        fn is_device_stopped(&self, _device_id: &str) -> bool {
            false
        }
        async fn resume_device(&self, _device_id: &str) {}
        async fn resume_all(&self) {
            let service = self.service.upgrade().unwrap();
            service.list(false, None).await.unwrap();
            if self.pauses.fetch_add(1, Ordering::SeqCst) == 0 {
                service.pause_device(None, UDID).await.unwrap();
            }
        }
    }
    let f = Fixture::new(UI).await;
    enable_device_support(&f.service, true).await;
    f.service.list(false, None).await.unwrap();
    f.service.pause_device(None, UDID).await.unwrap();
    f.service.attach_phone_bridge(Arc::new(ListsAndPausesOnce {
        service: Arc::downgrade(&f.service),
        pauses: AtomicUsize::new(0),
    }));

    for paused in [true, false] {
        f.service.resume_all_devices().await;
        let shown = |state: super::DeviceServiceState| {
            let iphone = state.devices.into_iter().find(|d| d.id == UDID);
            iphone.unwrap().paused
        };
        assert_eq!(shown(f.service.state().await), Some(paused));
        assert_eq!(
            shown(f.service.list(false, None).await.unwrap()),
            Some(paused)
        );
    }
    f.finish().await;
}
