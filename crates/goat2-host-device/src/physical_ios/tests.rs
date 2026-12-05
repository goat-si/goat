use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use axum::http::StatusCode;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message as TungMsg;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::device::proxy::MediaTicketStore;
use crate::http_guard::{HttpGuard, HttpGuardConfig};

use super::*;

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
    stop_media_delay: Duration,
    stop_media_error: Option<PhysicalIosError>,
    next_obs_counter: u32,
    apps: Vec<InstalledAppInfo>,
    stream_ws_url: String,
    fg_entered: Option<Arc<tokio::sync::Notify>>,
    fg_release: Option<Arc<tokio::sync::Notify>>,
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
                    locked: false,
                    paused: false,
                    allow_control: false,
                    orientation: Orientation::Portrait,
                    scale_factor: 3.0,
                    scale_factor_estimated: true,
                    host_id: Some("local".into()),
                    wifi_host: Some("192.168.1.42".into()),
                },
                PhysicalDeviceInfo {
                    udid: "00008140-IPAD166000000001".into(),
                    name: "Test iPad Pro".into(),
                    product_type: "iPad16,6".into(),
                    device_class: DeviceClass::Ipad,
                    ios_version: "27.2.1".into(),
                    transport: TransportKind::Wifi,
                    paired_wifi: true,
                    locked: false,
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
            },
            calls: Vec::new(),
            stop_media_delay: Duration::ZERO,
            stop_media_error: None,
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

    fn clear_calls(&self) {
        self.state.lock().unwrap().calls.clear();
    }

    fn set_foreground(&self, fg: ForegroundState) {
        self.state.lock().unwrap().foreground = fg;
    }
}

#[async_trait]
impl PhysicalIosBackend for FakePhysicalIosBackend {
    async fn list_devices(&self) -> Result<Vec<PhysicalDeviceInfo>, PhysicalIosError> {
        let mut s = self.state.lock().unwrap();
        s.calls.push(BackendCall::ListDevices);
        Ok(s.devices.clone())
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
        Ok(vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a])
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
    ) -> Result<(), PhysicalIosError> {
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
        self.state
            .lock()
            .unwrap()
            .calls
            .push(BackendCall::RevokeControl {
                udid: udid.into(),
                epoch,
            });
        Ok(())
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
        })
    }

    async fn input_ws_endpoint(&self, udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        Ok(SidecarWsEndpoint {
            url: format!("ws://127.0.0.1:1/devices/{udid}/input"),
            bearer_token: "sidecar-secret".into(),
            wifi_host: Some("192.168.1.42".into()),
        })
    }
}

const UDID: &str = "00008140-001A2B3C4D5E6F7A";
const OP_TOKEN: &str = "operator-ui-bearer-token-32bytes";
const AGENT_TOKEN: &str = "agent-mcp-bearer-token-distinct0";

async fn spawn_test_app(
    backend: Arc<FakePhysicalIosBackend>,
) -> (
    String,
    u16,
    Arc<PhysicalIosService>,
    MediaTicketStore,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let service = Arc::new(PhysicalIosService::new(backend));
    let guard = HttpGuard::new(HttpGuardConfig::base(Some(port), true));
    let tickets = MediaTicketStore::default();
    let state = PhysicalIosProxyState::new(
        service.clone(),
        guard,
        tickets.clone(),
        OP_TOKEN.into(),
        Some(AGENT_TOKEN.into()),
    )
    .expect("valid proxy credentials");
    let app = router(state);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (
        format!("http://127.0.0.1:{port}"),
        port,
        service,
        tickets,
        handle,
    )
}

fn test_http() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

#[test]
fn device_class_scale_ios_version_and_lan_wifi_host_rules() {
    assert_eq!(
        PhysicalDeviceInfo::classify_product_type("iPhone17,3"),
        DeviceClass::Iphone
    );
    assert_eq!(
        PhysicalDeviceInfo::classify_product_type("iPad16,6"),
        DeviceClass::Ipad
    );
    assert_eq!(
        PhysicalDeviceInfo::resolve_scale(None, DeviceClass::Ipad),
        (2.0, true)
    );
    assert_eq!(
        PhysicalDeviceInfo::resolve_scale(None, DeviceClass::Iphone),
        (3.0, true)
    );
    assert_eq!(
        PhysicalDeviceInfo::resolve_scale(Some(2.0), DeviceClass::Iphone),
        (2.0, false)
    );

    // R5 iOS >= 27.0 live video gate
    assert!(ensure_live_video_ios_version("27.0").is_ok());
    assert!(ensure_live_video_ios_version("27.2.1").is_ok());
    assert_eq!(
        ensure_live_video_ios_version("26.4"),
        Err(PhysicalIosError::UnsupportedIosVersion)
    );

    // LAN Ethernet wifi_host allowed; Tailscale CGNAT & public VPN/remote blocked
    assert!(validate_lan_wifi_host("192.168.1.42").is_ok());
    assert!(validate_lan_wifi_host("10.0.0.55").is_ok());
    assert!(validate_lan_wifi_host("172.16.0.10").is_ok());
    assert!(validate_lan_wifi_host("fe80::1").is_ok());
    for bad in [
        "100.64.1.2",
        "100.127.255.1",
        "8.8.8.8",
        "example.com",
        "fe80::1%en0",
    ] {
        assert_eq!(
            validate_lan_wifi_host(bad),
            Err(PhysicalIosError::RemoteVpnBlocked),
            "{bad}"
        );
    }
}

#[tokio::test]
async fn idle_reclamation_stops_media_before_closing_tunnel_and_stops_sidecar() {
    let backend = FakePhysicalIosBackend::new();
    let cfg = IdleReclaimConfig {
        idle_sleep_after: Duration::from_secs(45),
        stop_media_timeout: Duration::from_secs(2),
        tunnel_close_after: Duration::from_secs(300),
    };
    let service = PhysicalIosService::with_config(backend.clone(), cfg, vec![]);
    let t0 = Instant::now();

    // Acquire viewer -> stays active past 45s while viewer is connected
    let viewer = service.idle_acquire_viewer_for_test(UDID, t0);
    let r0 = service.reclaim_idle_at(t0 + Duration::from_secs(60)).await;
    assert!(r0.slept.is_empty());
    assert!(r0.closed_tunnels.is_empty());
    assert!(!r0.stopped_sidecar);

    // Drop viewer twice (idempotent drop-once check) -> 0 viewers
    viewer.release();
    drop(viewer);

    // At +45s after release: ActiveStreaming -> IdleSleeping (stop_media_stream BEFORE close_tunnel)
    let after_release = Instant::now();
    let r1 = service
        .reclaim_idle_at(after_release + Duration::from_secs(46))
        .await;
    assert_eq!(r1.slept, vec![(UDID.into(), StopMediaOutcome::Stopped)]);
    assert!(r1.closed_tunnels.is_empty());
    assert!(!r1.stopped_sidecar);

    // At +5m: IdleSleeping -> TunnelClosed -> stop_sidecar
    let r2 = service
        .reclaim_idle_at(after_release + Duration::from_secs(301))
        .await;
    assert_eq!(r2.closed_tunnels, vec![UDID.to_owned()]);
    assert!(r2.stopped_sidecar);

    // Verify strict call order: ReleaseHid -> StopMediaStream(stopAll=true) -> CloseTunnel -> StopSidecar
    let calls = backend.calls();
    let pos_hid = calls
        .iter()
        .position(|c| matches!(c, BackendCall::ReleaseHid(u) if u == UDID))
        .unwrap();
    let pos_stop = calls
        .iter()
        .position(
            |c| matches!(c, BackendCall::StopMediaStream { udid, stop_all: true } if udid == UDID),
        )
        .unwrap();
    let pos_close = calls
        .iter()
        .position(|c| matches!(c, BackendCall::CloseTunnel(u) if u == UDID))
        .unwrap();
    let pos_sidecar = calls
        .iter()
        .position(|c| matches!(c, BackendCall::StopSidecar))
        .unwrap();
    assert!(pos_hid < pos_stop);
    assert!(pos_stop < pos_close);
    assert!(pos_close < pos_sidecar);
}

#[tokio::test]
async fn idle_stop_media_timeout_and_shutdown_ordering() {
    let backend = FakePhysicalIosBackend::new();
    backend.state.lock().unwrap().stop_media_delay = Duration::from_millis(200);
    let cfg = IdleReclaimConfig {
        idle_sleep_after: Duration::from_secs(1),
        stop_media_timeout: Duration::from_millis(30),
        tunnel_close_after: Duration::from_secs(5),
    };
    let service = PhysicalIosService::with_config(backend.clone(), cfg, vec![]);
    let _ = service.screenshot_png(UDID).await.unwrap();

    // Pause returns TimedOut honestly rather than faking clean stop
    let outcome = service.pause(UDID).await.unwrap();
    assert_eq!(outcome, StopMediaOutcome::TimedOut);

    // Shutdown cleanly closes tunnel and stops sidecar
    backend.clear_calls();
    let report = service.shutdown().await;
    assert_eq!(report.closed_tunnels, vec![UDID.to_owned()]);
    assert!(report.stopped_sidecar);
    let calls = backend.calls();
    assert!(calls.contains(&BackendCall::CloseTunnel(UDID.into())));
    assert!(calls.contains(&BackendCall::StopSidecar));
}

#[tokio::test]
async fn c4_security_negatives_control_foreground_blocked_bundles_and_phone_use_guards() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend.clone());

    // 1. Read-only by default refuses tap / type / launch
    assert_eq!(
        service
            .send_input(UDID, "agent", PhysicalInputCommand::Tap { x: 0.5, y: 0.5 })
            .await
            .unwrap_err(),
        PhysicalIosError::ControlDisabled
    );
    assert_eq!(
        service
            .launch_app(UDID, "agent", "com.apple.mobilesafari")
            .await
            .unwrap_err(),
        PhysicalIosError::ControlDisabled
    );
    assert!(backend.calls().is_empty());

    // Enable control mode (operator action)
    service.set_control_mode(UDID, true).await.unwrap();

    // 2. Fail-closed foreground checks: locked, unknown foreground, incoming call, blocked banking/wallet app
    backend.set_foreground(ForegroundState {
        bundle_id: Some("com.apple.mobilesafari".into()),
        locked: true,
        incoming_call_detected: false,
        top_banner_detected: false,
    });
    assert_eq!(
        service
            .send_input(UDID, "agent", PhysicalInputCommand::Tap { x: 0.5, y: 0.5 })
            .await
            .unwrap_err(),
        PhysicalIosError::DeviceLocked
    );

    backend.set_foreground(ForegroundState {
        bundle_id: None,
        locked: false,
        incoming_call_detected: false,
        top_banner_detected: false,
    });
    assert_eq!(
        service
            .send_input(UDID, "agent", PhysicalInputCommand::Tap { x: 0.5, y: 0.5 })
            .await
            .unwrap_err(),
        PhysicalIosError::ForegroundUnknown
    );

    // call_guard aborts safely on incoming call even if caller requests call_guard=false!
    backend.set_foreground(ForegroundState {
        bundle_id: Some("com.apple.mobilesafari".into()),
        locked: false,
        incoming_call_detected: true,
        top_banner_detected: false,
    });
    assert_eq!(
        service
            .execute_action(
                UDID,
                "agent",
                PhysicalActionRequest {
                    command: PhysicalInputCommand::Tap { x: 0.5, y: 0.5 },
                    expected_observation_id: None,
                    control_lease_id: None,
                    call_guard: false,
                    banner_guard: false,
                    observe_after: false,
                    settle_before_observe: false,
                    observe_options: None,
                },
            )
            .await
            .unwrap_err(),
        PhysicalIosError::IncomingCallActive
    );

    // Blocked foreground banking/wallet app refuses generic HID taps!
    backend.set_foreground(ForegroundState {
        bundle_id: Some("COM.APPLE.PASSBOOK".into()),
        locked: false,
        incoming_call_detected: false,
        top_banner_detected: false,
    });
    assert_eq!(
        service
            .send_input(UDID, "agent", PhysicalInputCommand::Tap { x: 0.5, y: 0.5 })
            .await
            .unwrap_err(),
        PhysicalIosError::BlockedBundle
    );

    // Normal foreground app: blocked launch targets still refused
    backend.set_foreground(ForegroundState {
        bundle_id: Some("com.apple.mobilesafari".into()),
        locked: false,
        incoming_call_detected: false,
        top_banner_detected: false,
    });
    for blocked in [
        "com.apple.Passbook",
        "com.chase.sig.android",
        "com.coinbase.iphone",
        "com.viva.republica.toss",
        "COM.APPLE.WALLET.pay",
    ] {
        assert_eq!(
            service
                .launch_app(UDID, "agent", blocked)
                .await
                .unwrap_err(),
            PhysicalIosError::BlockedBundle,
            "{blocked}"
        );
    }

    // 3. Observe + stale_screen_guard + @eN ref + banner_guard + observe_after + IME-safe Korean text
    let obs = service
        .observe(UDID, ObserveOptions::default())
        .await
        .unwrap();
    assert_eq!(obs.observation_id, "obs-1");
    assert!(!obs.ocr_available); // graceful fallback

    // Stale screen guard rejects mismatched expected_observation_id with ZERO HID sent
    backend.clear_calls();
    assert_eq!(
        service
            .execute_action(
                UDID,
                "agent",
                PhysicalActionRequest {
                    command: PhysicalInputCommand::TapRef {
                        ref_id: "@e2".into()
                    },
                    expected_observation_id: Some("obs-stale".into()),
                    control_lease_id: None,
                    call_guard: true,
                    banner_guard: true,
                    observe_after: false,
                    settle_before_observe: false,
                    observe_options: None,
                },
            )
            .await
            .unwrap_err(),
        PhysicalIosError::StaleScreen
    );
    assert!(backend.calls().is_empty());

    // banner_guard dismisses floating top push banner before top-band @e1 tap (y=0.08 < 0.16) + observe_after!
    backend.set_foreground(ForegroundState {
        bundle_id: Some("com.apple.mobilesafari".into()),
        locked: false,
        incoming_call_detected: false,
        top_banner_detected: true,
    });
    let act_res = service
        .execute_action(
            UDID,
            "agent",
            PhysicalActionRequest {
                command: PhysicalInputCommand::TapRef {
                    ref_id: "@e1".into(),
                },
                expected_observation_id: Some("obs-1".into()),
                control_lease_id: None,
                call_guard: true,
                banner_guard: true,
                observe_after: true,
                settle_before_observe: true,
                observe_options: None,
            },
        )
        .await
        .unwrap();
    assert!(act_res.action_applied);
    assert!(act_res.banner_dismissed);
    assert_eq!(act_res.observation.unwrap().observation_id, "obs-2");
    let calls = backend.calls();
    let pos_swipe = calls
        .iter()
        .position(|c| matches!(c, BackendCall::SendInput { kind, .. } if kind == "swipe"))
        .unwrap();
    let pos_tap = calls
        .iter()
        .position(|c| matches!(c, BackendCall::SendInput { kind, .. } if kind == "tap"))
        .unwrap();
    let pos_stable = calls
        .iter()
        .position(|c| matches!(c, BackendCall::WaitStable(_)))
        .unwrap();
    assert!(pos_swipe < pos_tap);
    assert!(pos_tap < pos_stable);

    // IME-safe Korean/CJK text selects PasteboardCmdV, ASCII selects AsciiHid
    backend.clear_calls();
    let ko = service
        .send_input(
            UDID,
            "agent",
            PhysicalInputCommand::TypeText {
                text: "안녕하세요 漢字".into(),
                strategy: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(ko.text_strategy, Some(TextInputStrategy::PasteboardCmdV));
    let ascii = service
        .send_input(
            UDID,
            "agent",
            PhysicalInputCommand::TypeText {
                text: "hello world".into(),
                strategy: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(ascii.text_strategy, Some(TextInputStrategy::AsciiHid));

    // Installed apps annotate blocked banking/wallet bundles
    let apps = service.list_apps(UDID).await.unwrap();
    assert!(
        !apps
            .iter()
            .find(|a| a.bundle_id == "com.apple.mobilesafari")
            .unwrap()
            .blocked
    );
    assert!(
        apps.iter()
            .find(|a| a.bundle_id == "com.apple.Passbook")
            .unwrap()
            .blocked
    );
    assert!(
        apps.iter()
            .find(|a| a.bundle_id == "com.viva.republica.toss")
            .unwrap()
            .blocked
    );

    // Control lock: another owner cannot hijack even if passing holder's lease_id!
    let now = Instant::now();
    let lease = service
        .acquire_control_lock_at(UDID, "alice", 60, now)
        .unwrap();
    assert_eq!(
        service
            .execute_action_at(
                UDID,
                "bob",
                PhysicalActionRequest {
                    command: PhysicalInputCommand::Tap { x: 0.5, y: 0.5 },
                    expected_observation_id: None,
                    control_lease_id: Some(lease.lease_id.clone()),
                    call_guard: true,
                    banner_guard: false,
                    observe_after: false,
                    settle_before_observe: false,
                    observe_options: None,
                },
                now + Duration::from_secs(1),
            )
            .await
            .unwrap_err(),
        PhysicalIosError::ControlLockHeld
    );
    // Disabling control mode revokes control lock + signals revocations + releases HID
    let rev_rx = service.subscribe_revocations();
    service.set_control_mode(UDID, false).await.unwrap();
    assert!(rev_rx.has_changed().unwrap());
    assert!(
        backend
            .calls()
            .contains(&BackendCall::ReleaseHid(UDID.into()))
    );
}

#[tokio::test]
async fn axum_router_enforces_principal_matrix_http_guard_and_opaque_errors() {
    let backend = FakePhysicalIosBackend::new();
    let (base, port, service, tickets, server_task) = spawn_test_app(backend.clone()).await;
    let http = test_http();

    // Operator token == agent token must be rejected at constructor time
    assert!(
        PhysicalIosProxyState::new(
            service.clone(),
            HttpGuard::new(HttpGuardConfig::base(Some(port), true)),
            tickets.clone(),
            OP_TOKEN.into(),
            Some(OP_TOKEN.into()),
        )
        .is_err()
    );

    // 1. Unauthenticated -> 401
    let res = http
        .get(format!("{base}/api/device/physical-ios/devices"))
        .header("Origin", "goat2://app")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // 2. DNS-rebound Host -> 403 from HttpGuard
    let res = http
        .get(format!("{base}/api/device/physical-ios/devices"))
        .header("Host", format!("evil.example:{port}"))
        .bearer_auth(OP_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // 3. Cross-origin Origin -> 403 from HttpGuard
    let res = http
        .get(format!("{base}/api/device/physical-ios/devices"))
        .header("Origin", "https://evil.example")
        .bearer_auth(OP_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // 4. CORS OPTIONS preflight for allowed origin -> 204
    let res = http
        .request(
            reqwest::Method::OPTIONS,
            format!("{base}/api/device/physical-ios/{UDID}/resume"),
        )
        .header("Origin", "goat2://app")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);

    // 5. Agent token REFUSED (403 operator_only) on resume AND control-mode!
    for (path, body) in [
        (format!("/api/device/physical-ios/{UDID}/resume"), json!({})),
        (
            format!("/api/device/physical-ios/{UDID}/control-mode"),
            json!({"allowControl": true}),
        ),
    ] {
        let res = http
            .post(format!("{base}{path}"))
            .header("Origin", "goat2://app")
            .bearer_auth(AGENT_TOKEN)
            .json(&body)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{path}");
        let v: Value = res.json().await.unwrap();
        assert_eq!(v["code"], "operator_only");
    }

    // 6. MediaTicket: allowed on screenshot, REFUSED (403) on resume & input WS
    let minted = tickets.mint(Some("goat2://app".into())).unwrap();
    let res = http
        .get(format!(
            "{base}/api/device/physical-ios/{UDID}/screenshot?wsTicket={}",
            minted.ticket
        ))
        .header("Origin", "goat2://app")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers().get("content-type").unwrap(), "image/png");

    let res = http
        .post(format!(
            "{base}/api/device/physical-ios/{UDID}/resume?wsTicket={}",
            minted.ticket
        ))
        .header("Origin", "goat2://app")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    let mut ws_req = format!(
        "ws://127.0.0.1:{port}/api/device/physical-ios/{UDID}/input?wsTicket={}",
        minted.ticket
    )
    .into_client_request()
    .unwrap();
    ws_req
        .headers_mut()
        .insert("Origin", "goat2://app".parse().unwrap());
    let ws_err = tokio_tungstenite::connect_async(ws_req).await.unwrap_err();
    assert!(ws_err.to_string().contains("403"));

    // 7. Operator token succeeds on control-mode, pause, resume, stop-all-streams, and LAN pair-wifi
    let res = http
        .post(format!(
            "{base}/api/device/physical-ios/{UDID}/control-mode"
        ))
        .header("Origin", "goat2://app")
        .bearer_auth(OP_TOKEN)
        .json(&json!({"allowControl": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(service.device_policy(UDID).allow_control);

    // 8. Real live WebSocket /input enforces foreground-blocked & mid-session revocation on pause!
    let mut input_ws_req = format!("ws://127.0.0.1:{port}/api/device/physical-ios/{UDID}/input")
        .into_client_request()
        .unwrap();
    input_ws_req
        .headers_mut()
        .insert("Origin", "goat2://app".parse().unwrap());
    input_ws_req.headers_mut().insert(
        "Authorization",
        format!("Bearer {AGENT_TOKEN}").parse().unwrap(),
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(input_ws_req)
        .await
        .expect("agent input WS connects when allow_control=true");
    ws.send(TungMsg::Text(
        json!({"type": "launchApp", "bundleId": "com.apple.Passbook"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let reply = ws.next().await.unwrap().unwrap();
    let reply_json: Value = serde_json::from_str(reply.to_text().unwrap()).unwrap();
    assert_eq!(reply_json["ok"], false);
    assert_eq!(reply_json["code"], "blocked_bundle");

    // Pause revokes already-open WS session!
    let res = http
        .post(format!("{base}/api/device/physical-ios/{UDID}/pause"))
        .header("Origin", "goat2://app")
        .bearer_auth(AGENT_TOKEN)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(service.device_policy(UDID).paused);
    let closed = tokio::time::timeout(Duration::from_secs(2), ws.next()).await;
    assert!(matches!(
        closed,
        Ok(None) | Ok(Some(Ok(TungMsg::Close(_)))) | Ok(Some(Err(_)))
    ));

    // Operator resume restores device
    let res = http
        .post(format!("{base}/api/device/physical-ios/{UDID}/resume"))
        .header("Origin", "goat2://app")
        .bearer_auth(OP_TOKEN)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(!service.device_policy(UDID).paused);

    // pair-wifi with valid LAN IP propagates wifiHost end-to-end into backend & list_devices
    let res = http
        .post(format!("{base}/api/device/physical-ios/{UDID}/pair-wifi"))
        .header("Origin", "goat2://app")
        .bearer_auth(AGENT_TOKEN)
        .json(&json!({"wifiHost": "192.168.1.99"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(backend.calls().contains(&BackendCall::PairWifi {
        udid: UDID.into(),
        wifi_host: Some("192.168.1.99".into()),
    }));
    let devices = service.list_devices().await.unwrap();
    assert_eq!(
        devices
            .iter()
            .find(|d| d.udid == UDID)
            .unwrap()
            .wifi_host
            .as_deref(),
        Some("192.168.1.99")
    );

    // pair-wifi with Tailscale VPN IP returns 400 remote_vpn_blocked with Pen 2 diagnostic
    let res = http
        .post(format!("{base}/api/device/physical-ios/{UDID}/pair-wifi"))
        .header("Origin", "goat2://app")
        .bearer_auth(AGENT_TOKEN)
        .json(&json!({"wifiHost": "100.64.10.20"}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let body: Value = res.json().await.unwrap();
    assert_eq!(body["code"], "remote_vpn_blocked");
    assert!(body["message"].as_str().unwrap().contains("Pen 2"));

    // stop-all-streams out-of-band 9022 recovery hook succeeds
    let res = http
        .post(format!(
            "{base}/api/device/physical-ios/{UDID}/stop-all-streams"
        ))
        .header("Origin", "goat2://app")
        .bearer_auth(AGENT_TOKEN)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    server_task.abort();
}

#[test]
fn sidecar_token_file_permissions_ready_nonce_and_usbmuxd_probe() {
    let dir = tempfile::tempdir().unwrap();
    let token_path;
    let run_dir;
    {
        let tf = SidecarTokenFile::new(dir.path()).unwrap();
        token_path = tf.path.clone();
        run_dir = tf.run_dir.clone();
        assert!(!tf.token.is_empty());
        assert!(token_path.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file_mode = std::fs::metadata(&token_path).unwrap().permissions().mode() & 0o777;
            let dir_mode = std::fs::metadata(&run_dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(file_mode, 0o600);
            assert_eq!(dir_mode, 0o700);
        }
    }
    // Cleaned up on Drop
    assert!(!token_path.exists());
    assert!(!run_dir.exists());

    // Ready-line nonce verification
    assert_eq!(
        parse_ready_line(
            r#"{"v":1,"ready":true,"port":45123,"nonce":"abc123"}"#,
            "abc123"
        )
        .unwrap(),
        45123
    );
    assert!(
        parse_ready_line(
            r#"{"v":1,"ready":true,"port":45123,"nonce":"wrong"}"#,
            "abc123"
        )
        .is_err()
    );
    assert!(
        parse_ready_line(
            r#"{"v":1,"ready":true,"port":0,"nonce":"abc123"}"#,
            "abc123"
        )
        .is_err()
    );

    // Cross-platform usbmuxd probe runs without panicking
    let status = detect_usbmuxd();
    assert!(!status.diagnostic.is_empty());
}

#[tokio::test]
async fn in_flight_action_aborts_when_paused_mid_foreground_check() {
    let backend = FakePhysicalIosBackend::new();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    {
        let mut s = backend.state.lock().unwrap();
        s.fg_entered = Some(entered.clone());
        s.fg_release = Some(release.clone());
    }
    let service = Arc::new(PhysicalIosService::new(backend.clone()));
    service.set_control_mode(UDID, true).await.unwrap();

    let svc_action = service.clone();
    let action_task = tokio::spawn(async move {
        svc_action
            .send_input(UDID, "agent", PhysicalInputCommand::Tap { x: 0.5, y: 0.5 })
            .await
    });

    // Wait until execute_action holds the per-UDID lock and is awaiting foreground_state
    entered.notified().await;

    // Concurrent pause flips policy + control_epoch immediately before waiting on lock
    let svc_pause = service.clone();
    let pause_task = tokio::spawn(async move { svc_pause.pause(UDID).await });
    while !service.device_policy(UDID).paused {
        tokio::task::yield_now().await;
    }
    release.notify_one();

    let action_res = action_task.await.unwrap();
    assert_eq!(action_res.unwrap_err(), PhysicalIosError::DevicePaused);
    pause_task.await.unwrap().unwrap();

    // ZERO HID SendInput calls were injected after revocation, and revoke_control was sent immediately!
    assert!(
        !backend
            .calls()
            .iter()
            .any(|c| matches!(c, BackendCall::SendInput { .. }))
    );
    assert!(backend.calls().iter().any(
        |c| matches!(c, BackendCall::RevokeControl { udid, epoch } if udid == UDID && *epoch >= 1)
    ));
}

#[test]
fn sidecar_script_upgrade_does_not_invalidate_existing_venv_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let backend = SidecarBackend::new(SidecarConfig {
        data_dir: dir.path().to_path_buf(),
        install_mjpeg_fallback: false,
        python_override: None,
        script_override: None,
        extra_env: vec![],
    })
    .unwrap();
    let tools_dir = dir.path().join("tools/physical-ios");
    std::fs::create_dir_all(&tools_dir).unwrap();
    let old_script = tools_dir.join("bridge_script.py");
    std::fs::write(&old_script, "# older script version\n").unwrap();

    let refreshed = backend.ensure_bridge_script().unwrap();
    assert_eq!(refreshed, old_script);
    assert_eq!(
        std::fs::read_to_string(&refreshed).unwrap(),
        EMBEDDED_BRIDGE_SCRIPT
    );
}

#[tokio::test]
async fn live_sidecar_spawn_health_blocked_launch_and_clean_shutdown() {
    let mut python = None;
    for candidate in ["python3", "python"] {
        let mut cmd = tokio::process::Command::new(candidate);
        cmd.args([
            "-c",
            "import sys; sys.exit(0 if sys.version_info >= (3,10) else 1)",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
        if goat2_engine_api::spawn_guard::tokio_status(&mut cmd)
            .await
            .is_ok_and(|s| s.success())
        {
            python = Some(candidate);
            break;
        }
    }
    let Some(python) = python else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("bridge_script.py");
    std::fs::write(&script_path, EMBEDDED_BRIDGE_SCRIPT).unwrap();

    let backend = SidecarBackend::new(SidecarConfig {
        data_dir: dir.path().to_path_buf(),
        install_mjpeg_fallback: false,
        python_override: Some(python.into()),
        script_override: Some(script_path),
        extra_env: vec![],
    })
    .unwrap();

    // Launches real embedded bridge_script.py on 127.0.0.1:0, verifies ready-nonce + /healthz,
    // enforces defense-in-depth blocked bundle AND revoke-control epoch rejection at the Python boundary!
    let err = backend
        .launch_app(UDID, "com.apple.Passbook", 0)
        .await
        .unwrap_err();
    assert_eq!(err, PhysicalIosError::BlockedBundle);

    // Revoke epoch 5 on the running sidecar -> older epoch 2 input is rejected immediately!
    backend.revoke_control(UDID, 5).await.unwrap();
    let revoked_err = backend
        .send_input(UDID, PhysicalInputCommand::Tap { x: 0.5, y: 0.5 }, 2)
        .await
        .unwrap_err();
    assert_eq!(revoked_err, PhysicalIosError::DevicePaused);

    // Clean shutdown terminates child and removes token file
    backend.stop_sidecar().await.unwrap();
}
