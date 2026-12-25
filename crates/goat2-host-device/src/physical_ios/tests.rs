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

/// #5564: only a Linux host names the usbmuxd step; the code, status and public message stay those of
/// `sidecar_unavailable`, and the fixed hint never carries a socket path.
#[test]
fn unreachable_usbmuxd_names_the_linux_step_and_keeps_the_503_contract() {
    let linux = PhysicalIosError::usbmuxd_unreachable("linux");
    assert_eq!(
        linux,
        PhysicalIosError::NeedsSetup(PhysicalIosRecovery::UsbmuxdUnreachable)
    );
    assert_eq!(linux.code(), "sidecar_unavailable");
    assert_eq!(linux.http_status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(linux.public_message(), "Device service unavailable");
    assert!(!linux.retryable());
    let recovery = linux.recovery().expect("Linux names the usbmuxd step");
    assert_eq!(recovery.id(), "usbmuxd_unreachable");
    assert!(recovery.hint().contains("install usbmuxd"));
    assert!(!recovery.hint().contains('/'), "{}", recovery.hint());
    for os in ["macos", "windows"] {
        let other = PhysicalIosError::usbmuxd_unreachable(os);
        assert_eq!(other.code(), "sidecar_unavailable", "{os}");
        assert_eq!(other.recovery(), None, "{os}");
    }
}

#[path = "agent_apps_tests.rs"]
mod agent_apps_tests;
#[path = "contention_tests.rs"]
mod contention_tests;

#[derive(Debug, Clone, PartialEq)]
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
    SendLiveTouch {
        udid: String,
        event: PhysicalLiveTouchEvent,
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
    stop_media_delay: Duration,
    stop_media_error: Option<PhysicalIosError>,
    revoke_error: Option<PhysicalIosError>,
    close_tunnel_error: Option<PhysicalIosError>,
    next_obs_counter: u32,
    apps: Vec<InstalledAppInfo>,
    stream_ws_url: String,
    fg_entered: Option<Arc<tokio::sync::Notify>>,
    fg_release: Option<Arc<tokio::sync::Notify>>,
    stream_ws_entered: Option<Arc<tokio::sync::Notify>>,
    stream_ws_release: Option<Arc<tokio::sync::Notify>>,
    stream_ws_in_flight: usize,
    stream_ws_max_concurrent: usize,
    live_touch_hold_phase: Option<&'static str>,
    live_touch_entered: Option<Arc<tokio::sync::Notify>>,
    live_touch_release: Option<Arc<tokio::sync::Notify>>,
    release_hid_notify: Option<Arc<tokio::sync::Notify>>,
    /// Signalled when a screenshot capture starts; the capture then waits for a permit.
    shot_entered: Option<Arc<tokio::sync::Notify>>,
    shot_gate: Option<Arc<tokio::sync::Semaphore>>,
    /// Signalled when a keep-awake start begins; the start then waits for a permit.
    keep_awake_entered: Option<Arc<tokio::sync::Notify>>,
    keep_awake_gate: Option<Arc<tokio::sync::Semaphore>>,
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
            stop_media_delay: Duration::ZERO,
            stop_media_error: None,
            revoke_error: None,
            close_tunnel_error: None,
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
            stream_ws_entered: None,
            stream_ws_release: None,
            stream_ws_in_flight: 0,
            stream_ws_max_concurrent: 0,
            live_touch_hold_phase: None,
            live_touch_entered: None,
            live_touch_release: None,
            release_hid_notify: None,
            shot_entered: None,
            shot_gate: None,
            keep_awake_entered: None,
            keep_awake_gate: None,
        }
    }
}

pub(super) struct FakePhysicalIosBackend {
    state: StdMutex<FakeState>,
}

impl FakePhysicalIosBackend {
    pub(super) fn new() -> Arc<Self> {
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
        let (entered, gate) = {
            let mut s = self.state.lock().unwrap();
            s.calls.push(BackendCall::Screenshot(udid.into()));
            (s.shot_entered.clone(), s.shot_gate.clone())
        };
        if let Some(n) = entered {
            n.notify_one();
        }
        if let Some(gate) = gate {
            gate.acquire().await.unwrap().forget();
        }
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

    async fn send_live_touch(
        &self,
        udid: &str,
        event: PhysicalLiveTouchEvent,
        _control_epoch: u64,
        _orientation: Orientation,
    ) -> Result<(), PhysicalIosError> {
        let (entered, release) = {
            let mut s = self.state.lock().unwrap();
            s.calls.push(BackendCall::SendLiveTouch {
                udid: udid.into(),
                event: event.clone(),
            });
            let hold = s.live_touch_hold_phase == Some(event.phase());
            (
                hold.then(|| s.live_touch_entered.clone()).flatten(),
                hold.then(|| s.live_touch_release.clone()).flatten(),
            )
        };
        if let Some(n) = entered {
            n.notify_one();
        }
        if let Some(n) = release {
            n.notified().await;
        }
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
        let mut s = self.state.lock().unwrap();
        s.calls.push(BackendCall::RevokeControl {
            udid: udid.into(),
            epoch,
        });
        s.revoke_error.clone().map_or(Ok(()), Err)
    }

    async fn ax_elements(&self, _udid: &str) -> Result<Value, PhysicalIosError> {
        Ok(json!({ "elements": [] }))
    }

    async fn release_hid(&self, udid: &str) -> Result<(), PhysicalIosError> {
        let notify = {
            let mut s = self.state.lock().unwrap();
            s.calls.push(BackendCall::ReleaseHid(udid.into()));
            s.release_hid_notify.clone()
        };
        if let Some(n) = notify {
            n.notify_one();
        }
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
        let mut s = self.state.lock().unwrap();
        s.calls.push(BackendCall::CloseTunnel(udid.into()));
        s.close_tunnel_error.clone().map_or(Ok(()), Err)
    }

    async fn stop_sidecar(&self) -> Result<(), PhysicalIosError> {
        self.state
            .lock()
            .unwrap()
            .calls
            .push(BackendCall::StopSidecar);
        Ok(())
    }

    async fn set_keep_awake(&self, udid: &str, enabled: bool) -> Result<bool, PhysicalIosError> {
        let (entered, gate) = {
            let mut s = self.state.lock().unwrap();
            if enabled {
                (s.keep_awake_entered.clone(), s.keep_awake_gate.clone())
            } else {
                s.keep_awake_calls.push((udid.into(), enabled));
                return Ok(false);
            }
        };
        if let Some(n) = entered {
            n.notify_one();
        }
        if let Some(gate) = gate {
            gate.acquire().await.unwrap().forget();
        }
        // Recorded when the start takes effect, so a start that lands late is ordered last.
        let mut s = self.state.lock().unwrap();
        s.keep_awake_calls.push((udid.into(), enabled));
        Ok(s.keep_awake_ok)
    }

    async fn stream_ws_endpoint(&self, _udid: &str) -> Result<SidecarWsEndpoint, PhysicalIosError> {
        let (url, entered, release) = {
            let mut s = self.state.lock().unwrap();
            s.stream_ws_in_flight += 1;
            if s.stream_ws_in_flight > s.stream_ws_max_concurrent {
                s.stream_ws_max_concurrent = s.stream_ws_in_flight;
            }
            (
                s.stream_ws_url.clone(),
                s.stream_ws_entered.clone(),
                s.stream_ws_release.clone(),
            )
        };
        if let Some(n) = entered {
            n.notify_one();
        }
        if let Some(n) = release {
            n.notified().await;
        }
        self.state.lock().unwrap().stream_ws_in_flight -= 1;
        Ok(SidecarWsEndpoint {
            url,
            bearer_token: "sidecar-secret".into(),
            wifi_host: Some("192.168.1.42".into()),
            tailnet_port: None,
        })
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

pub(super) const UDID: &str = "00008140-001A2B3C4D5E6F7A";
pub(super) const OP_TOKEN: &str = "operator-ui-bearer-token-32bytes";
pub(super) const AGENT_TOKEN: &str = "agent-mcp-bearer-token-distinct0";

pub(super) async fn spawn_test_app(
    backend: Arc<dyn PhysicalIosBackend>,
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

pub(super) fn test_http() -> reqwest::Client {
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

    // Discovery reports the version with or without the OS name.
    for (raw, major) in [
        ("18.6.2", Some(18)),
        ("iOS 18.6.2", Some(18)),
        ("iPadOS 18.6.2", Some(18)),
        (" ios 26.1 ", Some(26)),
        ("iOS 27.0", Some(27)),
        ("27", Some(27)),
        ("", None),
        ("iOS", None),
        ("iOS x.1", None),
        ("18..6", None),
        ("Android 15", None),
    ] {
        assert_eq!(parse_ios_major_version(raw), major, "{raw:?}");
    }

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
        observed_bundle_ids: vec![],
    });
    assert_eq!(
        service
            .send_input(UDID, "agent", PhysicalInputCommand::Tap { x: 0.5, y: 0.5 })
            .await
            .unwrap_err(),
        PhysicalIosError::DeviceLocked
    );

    // Real iOS 27 axAuditDaemon yields caption + platform_identifier without bundleId:
    // an explicitly unlocked device with no incoming call and bundle_id=None is permitted.
    backend.set_foreground(ForegroundState {
        bundle_id: None,
        locked: false,
        incoming_call_detected: false,
        top_banner_detected: false,
        observed_bundle_ids: vec![],
    });
    assert!(
        service
            .send_input(UDID, "agent", PhysicalInputCommand::Tap { x: 0.5, y: 0.5 })
            .await
            .is_ok()
    );
    backend.clear_calls();

    // call_guard aborts safely on incoming call even if caller requests call_guard=false!
    backend.set_foreground(ForegroundState {
        bundle_id: Some("com.apple.mobilesafari".into()),
        locked: false,
        incoming_call_detected: true,
        top_banner_detected: false,
        observed_bundle_ids: vec![],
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
                    orientation: None,
                },
            )
            .await
            .unwrap_err(),
        PhysicalIosError::IncomingCallActive
    );

    // Default hands-free mode: block_sensitive_apps defaults to false, so once agent control
    // is enabled, foreground banking/wallet apps and launches are permitted.
    assert!(!service.block_sensitive_apps());
    backend.set_foreground(ForegroundState {
        bundle_id: Some("COM.APPLE.PASSBOOK".into()),
        locked: false,
        incoming_call_detected: false,
        top_banner_detected: false,
        observed_bundle_ids: vec![],
    });
    assert!(
        service
            .send_input(UDID, "agent", PhysicalInputCommand::Tap { x: 0.5, y: 0.5 })
            .await
            .is_ok(),
        "default hands-free mode (block_sensitive_apps=false) must allow taps on sensitive apps"
    );
    assert!(
        service
            .launch_app(UDID, "agent", "com.vivarepublica.cash")
            .await
            .is_ok(),
        "default hands-free mode (block_sensitive_apps=false) must allow launching Toss"
    );
    let default_apps = service.list_apps(UDID).await.unwrap();
    assert!(
        default_apps.iter().all(|a| !a.blocked),
        "default block_sensitive_apps=false should not mark installed apps blocked"
    );

    // Opt-in sensitive-app blocking (block_sensitive_apps=true): fail-closed on foreground
    // sensitive apps and all blocked bundle prefixes including real Toss iOS.
    service.set_block_sensitive_apps(true);
    assert!(service.block_sensitive_apps());
    assert_eq!(
        service
            .send_input(UDID, "agent", PhysicalInputCommand::Tap { x: 0.5, y: 0.5 })
            .await
            .unwrap_err(),
        PhysicalIosError::BlockedBundle
    );

    // Normal foreground app: blocked launch targets still refused when opt-in blocking is on
    backend.set_foreground(ForegroundState {
        bundle_id: Some("com.apple.mobilesafari".into()),
        locked: false,
        incoming_call_detected: false,
        top_banner_detected: false,
        observed_bundle_ids: vec![],
    });
    for blocked in [
        "com.apple.Passbook",
        "com.chase.sig.android",
        "com.coinbase.iphone",
        "com.vivarepublica.cash",
        "com.viva.republica.toss",
        "viva.republica.toss",
        "com.kakaobank.channel",
        "com.kbcard.cxh.appcard",
        "com.nhbank.allonebank",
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
                    orientation: None,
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
        observed_bundle_ids: vec![],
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
                orientation: None,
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

    // IME-safe PasteboardCmdV is default for both Korean/CJK and ASCII text;
    // explicit AsciiHid override still routes through ASCII HID.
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
    assert_eq!(ascii.text_strategy, Some(TextInputStrategy::PasteboardCmdV));
    let explicit_ascii = service
        .send_input(
            UDID,
            "agent",
            PhysicalInputCommand::TypeText {
                text: "hello world".into(),
                strategy: Some(TextInputStrategy::AsciiHid),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        explicit_ascii.text_strategy,
        Some(TextInputStrategy::AsciiHid)
    );

    // Installed apps annotate blocked banking/wallet bundles when opt-in blocking is enabled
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

    // AxPress resolves via cached observation ref_id and routes cleanly to backend
    backend.clear_calls();
    service
        .execute_action(
            UDID,
            "agent",
            PhysicalActionRequest {
                command: PhysicalInputCommand::AxPress {
                    label: None,
                    index: None,
                    ref_id: Some("@e1".into()),
                },
                expected_observation_id: Some("obs-2".into()),
                control_lease_id: None,
                call_guard: true,
                banner_guard: false,
                observe_after: false,
                settle_before_observe: false,
                observe_options: None,
                orientation: None,
            },
        )
        .await
        .unwrap();
    assert!(
        backend
            .calls()
            .iter()
            .any(|c| matches!(c, BackendCall::SendInput { kind, .. } if kind == "ax_press"))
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
                    orientation: None,
                },
                now + Duration::from_secs(1),
            )
            .await
            .unwrap_err(),
        PhysicalIosError::ControlLockHeld
    );
    // Disabling control mode revokes control lock + signals revocations + releases HID
    let rev_rx = service.subscribe_device_revocations(UDID);
    service.set_control_mode(UDID, false).await.unwrap();
    assert!(rev_rx.has_changed().unwrap());
    assert!(
        backend
            .calls()
            .contains(&BackendCall::ReleaseHid(UDID.into()))
    );
}

#[tokio::test]
async fn only_operator_may_start_usb_trust_pairing() {
    let dir = tempfile::tempdir().unwrap();
    let backend = SidecarBackend::new(SidecarConfig {
        data_dir: dir.path().to_path_buf(),
        install_mjpeg_fallback: false,
        python_override: None,
        script_override: None,
        extra_env: vec![],
    })
    .unwrap();
    let (base, _, _, _, server) = spawn_test_app(Arc::new(backend)).await;
    // A disallowed address proves only the operator reaches validation without starting a device.
    for (token, expected) in [
        (AGENT_TOKEN, "operator_only"),
        (OP_TOKEN, "remote_vpn_blocked"),
    ] {
        let response = test_http()
            .post(format!("{base}/api/device/physical-ios/{UDID}/pair-wifi"))
            .header("Origin", "goat2://app")
            .bearer_auth(token)
            .json(&json!({"wifiHost": "100.64.1.2"}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.json::<Value>().await.unwrap()["code"], expected);
    }
    server.abort();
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

    // 8. Real live WebSocket /input respects opt-in block_sensitive_apps & mid-session revocation!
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
    // Default block_sensitive_apps=false permits launching sensitive apps once control is enabled
    ws.send(TungMsg::Text(
        json!({"type": "launchApp", "bundleId": "com.vivarepublica.cash"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let allow_reply = ws.next().await.unwrap().unwrap();
    let allow_json: Value = serde_json::from_str(allow_reply.to_text().unwrap()).unwrap();
    assert_eq!(allow_json["ok"], true);

    // Opt-in block_sensitive_apps=true refuses sensitive bundles fail-closed
    service.set_block_sensitive_apps(true);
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
    // enforces opt-in blocked bundle AND revoke-control epoch rejection at the Python boundary!
    // Default (block_sensitive_apps=false) does NOT fail with BlockedBundle at the policy gate.
    let default_err = backend
        .launch_app(UDID, "com.vivarepublica.cash", 0)
        .await
        .unwrap_err();
    assert_ne!(default_err, PhysicalIosError::BlockedBundle);

    // Opt-in (block_sensitive_apps=true) enforces fail-closed BlockedBundle for both Wallet & Toss.
    backend.set_block_sensitive_apps(true);
    let err = backend
        .launch_app(UDID, "com.apple.Passbook", 0)
        .await
        .unwrap_err();
    assert_eq!(err, PhysicalIosError::BlockedBundle);
    let toss_err = backend
        .launch_app(UDID, "com.vivarepublica.cash", 0)
        .await
        .unwrap_err();
    assert_eq!(toss_err, PhysicalIosError::BlockedBundle);

    // The person's own list reaches the bridge: an allowed app passes this gate, an added one does not.
    backend.set_protected_apps(goat2_contracts::PhoneProtectedApps {
        added: ["com.example.diary".to_owned()].into(),
        excluded: ["com.vivarepublica.cash".to_owned()].into(),
    });
    let excluded_err = backend
        .launch_app(UDID, "com.vivarepublica.cash", 0)
        .await
        .unwrap_err();
    assert_ne!(excluded_err, PhysicalIosError::BlockedBundle);
    backend.set_block_sensitive_apps(false);
    let added_err = backend
        .launch_app(UDID, "com.example.Diary", 0)
        .await
        .unwrap_err();
    assert_eq!(added_err, PhysicalIosError::BlockedBundle);

    // Revoke epoch 5 on the running sidecar -> older epoch 2 input is rejected immediately!
    backend.revoke_control(UDID, 5).await.unwrap();
    let revoked_err = backend
        .send_input(
            UDID,
            PhysicalInputCommand::Tap { x: 0.5, y: 0.5 },
            2,
            Orientation::Portrait,
        )
        .await
        .unwrap_err();
    assert_eq!(revoked_err, PhysicalIosError::DevicePaused);

    // Clean shutdown terminates child and removes token file
    backend.stop_sidecar().await.unwrap();
}

pub(super) async fn find_python310_for_test() -> Option<&'static str> {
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
            return Some(candidate);
        }
    }
    None
}

#[tokio::test]
async fn bridge_script_supports_pmd3_11_69_async_apis_and_sync_mocks() {
    let Some(python) = find_python310_for_test().await else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("bridge_script.py");
    std::fs::write(&script_path, EMBEDDED_BRIDGE_SCRIPT).unwrap();

    // Exercises ALL 8 real-hardware pymobiledevice3==11.69.1 + pmd-pytcp API paths:
    //   1. Rootless userspace tunnels: PreferredRsdTunnel (USB) + UserspaceRsdTunnel/USE_USERSPACE_TUNNEL (Wi-Fi)
    //   2. Live video RTP via open_media_receiver (no raw loop.create_datagram_endpoint)
    //   3. Touch/swipe via UniversalHIDServiceService + touch_session + send_touchscreen(194/2, 0..65535)
    //   4. Text via PasteboardService.set([text_item], GENERAL_PASTEBOARD) + Cmd+V (default even for ASCII) + ASCII fallback
    //   5. Screenshot via ScreenCaptureService.capture_screenshot(requested_format="png")
    //   6. App list via AppServiceService.list_apps()
    //   7. Wi-Fi pairing via set_enable_wifi_connections(True) + RemotePairingLockdownService
    //   8. Lock state via DeviceInfoService.get_lockstate() + unlocked bundleId=None iOS 27 guard + Korean bank blocklist
    // AND verifies synchronous legacy mocks remain backwards compatible.
    let harness = r#"
import ast
import asyncio
import contextlib
import importlib.util
import pathlib
import plistlib
import struct
import sys
import tempfile
import types

script_path = sys.argv[1]
source = open(script_path, "r", encoding="utf-8").read()
ast.parse(source)
assert "create_datagram_endpoint" not in source, "raw host UDP socket must be replaced by open_media_receiver"

spec = importlib.util.spec_from_file_location("bridge_script_under_test", script_path)
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)


def make_rtp_packet(seq, ts, ssrc, nal, marker=True):
    b0 = 0x80
    b1 = (0x80 if marker else 0x00) | 96
    return struct.pack("!BBHII", b0, b1, seq, ts, ssrc) + nal


def install_fake_pmd3(async_mode: bool):
    for key in [k for k in list(sys.modules) if k == "pymobiledevice3" or k.startswith("pymobiledevice3.")]:
        del sys.modules[key]

    events = []
    record_dir = tempfile.TemporaryDirectory()
    state = {"lockstate": {"deviceLocked": False}, "pb_fail": False, "stream_9022": False, "records": record_dir}
    udid = "00008140-001A2B3C4D5E6F7A"

    class FakeMux:
        def __init__(self):
            self.serial = udid
            self.is_network = False

    class FakeLockdown:
        def __init__(self, serial):
            self.serial = serial
            self.udid = serial
            self.paired = True
            self.all_values = {
                "DeviceName": "Owner iPhone 15 Pro Max",
                "ProductType": "iPhone16,2",
                "ProductVersion": "27.3",
                "PasswordProtected": False,
                "EnableWifiConnections": True,
            }
            self.closed = False
            self.wifi_enabled = False

        if async_mode:
            async def get_value(self, domain=None, key=None):
                if key == "LockState":
                    return "Unlocked"
                return self.all_values

            async def set_enable_wifi_connections(self, value):
                self.wifi_enabled = bool(value)
                events.append(("set_enable_wifi", bool(value)))

            async def close(self):
                self.closed = True
                events.append(("lockdown_close", self.serial))
        else:
            def get_value(self, domain=None, key=None):
                if key == "LockState":
                    return "Unlocked"
                return self.all_values

            def close(self):
                self.closed = True
                events.append(("lockdown_close", self.serial))

    class FakeTunnelResult:
        def __init__(self):
            self.address = "fd00::1"
            self.port = 54321
            self.client_address = "fd00::2"

    class FakeTunnelProxy:
        def __init__(self, service, remote_identifier=None):
            self.service = service
            self.remote_identifier = remote_identifier

        @contextlib.asynccontextmanager
        async def start_tunnel(self):
            events.append(("tunnel_legacy_enter", None))
            try:
                yield FakeTunnelResult()
            finally:
                events.append(("tunnel_legacy_exit", None))

    class FakeRsdService:
        def __init__(self, addr):
            self.address = addr

    class FakeRsd:
        def __init__(self, addr):
            self.addr = addr
            self.service = FakeRsdService(addr)
            self.connected = False
            self.closed = False

        async def connect(self):
            self.connected = True
            events.append(("rsd_connect", self.addr))

        async def close(self):
            self.closed = True
            events.append(("rsd_close", self.addr))

    class FakePreferredRsdTunnel:
        def __init__(self, serial=None, autopair=True, prefer_native=False):
            self.serial = serial
            self.autopair = autopair
            self.rsd = None

        async def aopen(self):
            events.append(("preferred_tunnel_open", self.serial, self.autopair))
            self.rsd = FakeRsd(("fd00::1", 54321))
            return self.rsd

        async def aclose(self):
            events.append(("preferred_tunnel_close", self.serial))

    class FakeTunnelProvider:
        def __init__(self, service, lockdown=None):
            self.service = service
            self.lockdown = lockdown

    class FakeUserspaceRsdTunnel:
        def __init__(self, serial=None, autopair=True, provider_factory=None, **kw):
            self.serial = serial
            self.autopair = autopair
            self.provider_factory = provider_factory

        async def aopen(self):
            assert self.autopair is False
            provider = await self.provider_factory()
            events.append(("userspace_wifi_open", self.serial, getattr(provider.service, "hostname", None)))
            return FakeRsd(("fd00::10", 54322))

        async def aclose(self):
            events.append(("userspace_wifi_close", self.serial))

    class FakeRemotePairingCompletedError(Exception):
        pass

    class FakeRemotePairingLockdownService:
        def __init__(self, ld):
            self.ld = ld
            self.ed25519_private_key = b"0" * 32

        pair_record_path = pathlib.Path(record_dir.name) / f"remote_{udid}.plist"

        def save_pair_record(self):
            self.pair_record_path.write_bytes(plistlib.dumps({"private_key": self.ed25519_private_key}))

        async def _send_receive_pairing_data(self, data):
            raise AssertionError("not reached")

        async def _save_pair_record_on_peer(self):
            self.ed25519_private_key = b"n" * 32

        @classmethod
        async def create(cls, ld):
            events.append(("rp_lockdown_create", ld.serial))
            return cls(ld)

        async def connect(self, autopair=True):
            events.append(("rp_lockdown_connect", autopair))
            if state.get("deny_pairing"):
                class UserDeniedPairingError(Exception):
                    pass
                raise UserDeniedPairingError()
            if self.pair_record_path.exists():
                self.client_cip = object()
                return
            assert autopair
            await self._save_pair_record_on_peer()
            raise FakeRemotePairingCompletedError("paired")

        async def close(self):
            events.append(("rp_lockdown_close", self.ld.serial))

    class FakeRemotePairingTunnelSvc:
        def __init__(self, hostname):
            self.hostname = hostname

        async def close(self):
            events.append(("rp_tunnel_svc_close", self.hostname))

    class FakeDeviceInfoService:
        def __init__(self, rsd):
            self.entered = False

        async def __aenter__(self):
            self.entered = True
            return self

        async def __aexit__(self, *args):
            events.append(("device_info_exit", self.entered))

        async def get_lockstate(self):
            assert self.entered
            events.append(("get_lockstate", dict(state["lockstate"])))
            return dict(state["lockstate"])

    class FakeAxElem:
        def __init__(self):
            self.caption = "Search"
            self.spoken_description = "Search button"
            self.platform_identifier = "search_btn"
            self.value = "Search"
            self.type = "button"
            if not async_mode:
                self.bundle_id = "com.apple.mobilesafari"
                self.label = "Search"

    class FakeAccessibilityAudit:
        def __init__(self, rsd):
            self.rsd = rsd
            self.entered = False

        if async_mode:
            async def __aenter__(self):
                self.entered = True
                return self

            async def __aexit__(self, *args):
                events.append(("ax_exit", self.entered))

            async def set_show_visuals(self, value):
                assert self.entered
                events.append(("ax_visuals", value))

            async def iter_elements(self):
                assert self.entered
                yield FakeAxElem()
        else:
            def set_show_visuals(self, value):
                events.append(("ax_visuals", value))

            def iter_elements(self):
                return [FakeAxElem()]

    class FakeScreenCaptureService:
        def __init__(self, rsd):
            self.entered = False

        async def __aenter__(self):
            self.entered = True
            return self

        async def __aexit__(self, *args):
            events.append(("screen_capture_exit", self.entered))

        async def capture_screenshot(self, display_unique_id=None, requested_format="png"):
            assert self.entered
            events.append(("capture_screenshot", requested_format))
            return {"image": b"\x89PNG\r\n\x1a\ncoredevice", "imageFormat": requested_format}

    class FakeScreenshotService:
        def __init__(self, rsd):
            pass

        def take_screenshot(self):
            return b"\x89PNG\r\n\x1a\nlegacy"

    class FakeInstallationProxyService:
        def __init__(self, ld):
            pass

        def get_apps(self):
            return {
                "com.apple.mobilesafari": {
                    "CFBundleDisplayName": "Safari",
                    "CFBundleShortVersionString": "27.3",
                }
            }

    class FakeSpringBoardService:
        def __init__(self, ld):
            self.entered = False

        if async_mode:
            async def __aenter__(self):
                self.entered = True
                return self

            async def __aexit__(self, *args):
                events.append(("springboard_exit", self.entered))

            async def get_icon_state(self):
                assert self.entered
                return [["com.apple.mobilephone"], ["com.apple.mobilesafari"]]
        else:
            def get_icon_state(self):
                return [["com.apple.mobilephone"], ["com.apple.mobilesafari"]]

    class FakeIndigoHid:
        def __init__(self, rsd):
            self.entered = False

        async def __aenter__(self):
            self.entered = True
            return self

        async def __aexit__(self, *args):
            events.append(("indigo_exit", self.entered))

        if not async_mode:
            async def send_touch(self, x, y):
                events.append(("hid_send_touch", round(x, 2), round(y, 2)))

            async def send_swipe(self, x1, y1, x2, y2, duration=0.25):
                events.append(("hid_send_swipe", round(x1, 2), round(y2, 2)))

            async def send_text(self, text):
                events.append(("hid_send_text", text))

            async def send_key(self, key, modifiers=()):
                events.append(("hid_send_key", key, list(modifiers)))

        async def send_button(self, page, code, state_val):
            assert self.entered
            events.append(("hid_button", page, code, state_val))

    class FakeUniversalHid:
        def __init__(self, rsd):
            self.entered = False

        async def __aenter__(self):
            self.entered = True
            return self

        async def __aexit__(self, *args):
            events.append(("uhid_exit", self.entered))

        async def active_touchscreen_service_id(self):
            assert self.entered
            return 257

        async def send_touchscreen(self, state_val, x, y, service_id=257):
            assert self.entered
            assert 0 <= x <= 65535 and 0 <= y <= 65535
            events.append(("uhid_touch", state_val, x, y, service_id))

        async def create_keyboard_service(self):
            assert self.entered
            events.append(("uhid_create_kbd", 1))
            return 42

        async def send_keyboard(self, service_id, usage_codes=()):
            assert self.entered
            events.append(("uhid_kbd", service_id, list(usage_codes)))

    @contextlib.asynccontextmanager
    async def fake_touch_session(rsd, *, display_id=1):
        events.append(("touch_session_enter", display_id))
        async with FakeUniversalHid(rsd) as uhid:
            try:
                yield uhid
            finally:
                events.append(("touch_session_exit", display_id))

    class FakePasteboard:
        def __init__(self, rsd):
            self.entered = False

        async def __aenter__(self):
            self.entered = True
            return self

        async def __aexit__(self, *args):
            events.append(("pb_exit", self.entered))

        if async_mode:
            async def set(self, items, pasteboard_name="general"):
                assert self.entered
                if state["pb_fail"]:
                    raise RuntimeError("pasteboard temporarily unavailable")
                events.append(("pb_set", items, pasteboard_name))
                return {"ok": True}
        else:
            async def set_pasteboard(self, content):
                events.append(("pb_set_pasteboard", content))

    class FakeAppService:
        def __init__(self, rsd):
            self.entered = False

        async def __aenter__(self):
            self.entered = True
            return self

        async def __aexit__(self, *args):
            events.append(("app_exit", self.entered))

        if async_mode:
            async def launch_application(self, bundle_id, kill_existing=True):
                assert self.entered
                events.append(("launch_app", bundle_id, kill_existing))

            async def list_apps(self):
                assert self.entered
                events.append(("app_list_coredevice", True))
                return [
                    {"bundleIdentifier": "com.apple.mobilesafari", "name": "Safari", "bundleVersion": "27.3"},
                    {"bundleIdentifier": "viva.republica.toss", "name": "Toss", "bundleVersion": "5.0"},
                    {"bundleIdentifier": "com.kakaobank.channel", "name": "KakaoBank", "bundleVersion": "3.1"},
                ]
        else:
            async def launch_application(self, bundle_id):
                assert self.entered
                events.append(("launch_app", bundle_id))

    class FakeDisplayService:
        def __init__(self, rsd):
            self.entered = False

        async def __aenter__(self):
            self.entered = True
            return self

        async def __aexit__(self, *args):
            events.append(("display_exit", self.entered))

        async def start_video_stream(self, receiver_ip, receiver_port, sender_ip, ltrp_enabled=False):
            assert self.entered
            if state["stream_9022"]:
                raise RuntimeError("CoreDevice error 9022: media sensor in use")
            events.append(("start_video_stream", receiver_ip, receiver_port, sender_ip, ltrp_enabled))
            return {"connection": {"streamConfig": {"SourcePort": 50000, "LocalSSRC": 111, "RemoteSSRC": 222}}}

        async def stop_media_stream(self, stop_all=True):
            events.append(("stop_media", stop_all))

        @staticmethod
        async def stop_all_streams(rsd):
            events.append(("stop_all_streams", True))

    class FakeUdpTransport:
        def __init__(self):
            self.local_ip = "fd00::2"
            self.port = 55555
            # Valid single non-IRAP HEVC NAL unit (type 1, layer=0, tid=1 -> 0x02, 0x01)
            self._packets = [make_rtp_packet(1, 90000, 111, b"\x02\x01\xaa\xbb", marker=True), b""]

        async def recv(self, bufsize=65535):
            return self._packets.pop(0) if self._packets else b""

        async def sendto(self, data, ip, port):
            events.append(("udp_sendto", ip, port, len(data)))

        def close(self):
            events.append(("udp_close", self.port))

    def mk_mod(name):
        m = types.ModuleType(name)
        m.__spec__ = importlib.util.spec_from_loader(name, loader=None)
        sys.modules[name] = m
        return m

    mk_mod("pymobiledevice3")
    usbmux = mk_mod("pymobiledevice3.usbmux")
    if async_mode:
        async def list_devices():
            return [FakeMux()]
    else:
        def list_devices():
            return [FakeMux()]
    usbmux.list_devices = list_devices

    lockdown_mod = mk_mod("pymobiledevice3.lockdown")
    if async_mode:
        async def create_using_usbmux(serial=None, autopair=True, connection_type=None, pair_timeout=None):
            assert not autopair or (connection_type == "USB" and pair_timeout == 20)
            events.append(("create_using_usbmux", serial, autopair))
            return FakeLockdown(serial)
    else:
        def create_using_usbmux(serial=None, autopair=True, connection_type=None, pair_timeout=None):
            assert not autopair or (connection_type == "USB" and pair_timeout == 20)
            events.append(("create_using_usbmux", serial, autopair))
            return FakeLockdown(serial)
    lockdown_mod.create_using_usbmux = create_using_usbmux

    mk_mod("pymobiledevice3.remote")
    rsd_mod = mk_mod("pymobiledevice3.remote.remote_service_discovery")
    rsd_mod.RemoteServiceDiscoveryService = FakeRsd
    tunnel_mod = mk_mod("pymobiledevice3.remote.tunnel_service")
    tunnel_mod.USE_USERSPACE_TUNNEL = False
    tunnel_mod.CoreDeviceTunnelProxy = FakeTunnelProxy
    async def create_rp(remote_identifier, hostname, port, autopair=True, connect_timeout=None):
        return FakeRemotePairingTunnelSvc(hostname)
    async def get_rp_services(udid=None):
        return [FakeRemotePairingTunnelSvc("192.168.1.42")]
    tunnel_mod.create_core_device_tunnel_service_using_remotepairing = create_rp
    tunnel_mod.get_remote_pairing_tunnel_services = get_rp_services
    tunnel_mod.RemotePairingLockdownService = FakeRemotePairingLockdownService
    tunnel_mod.RemotePairingCompletedError = FakeRemotePairingCompletedError
    if async_mode:
        rsd_tunnel_mod = mk_mod("pymobiledevice3.remote.rsd_tunnel")
        rsd_tunnel_mod.PreferredRsdTunnel = FakePreferredRsdTunnel
        userspace_mod = mk_mod("pymobiledevice3.remote.userspace_tunnel")
        userspace_mod.UserspaceRsdTunnel = FakeUserspaceRsdTunnel
        userspace_mod.TunnelProvider = FakeTunnelProvider

    mk_mod("pymobiledevice3.services")
    ax_mod = mk_mod("pymobiledevice3.services.accessibilityaudit")
    ax_mod.AccessibilityAudit = FakeAccessibilityAudit
    shot_mod = mk_mod("pymobiledevice3.services.screenshot")
    shot_mod.ScreenshotService = FakeScreenshotService
    inst_mod = mk_mod("pymobiledevice3.services.installation_proxy")
    inst_mod.InstallationProxyService = FakeInstallationProxyService
    sb_mod = mk_mod("pymobiledevice3.services.springboard")
    sb_mod.SpringBoardServicesService = FakeSpringBoardService

    mk_mod("pymobiledevice3.remote.core_device")
    hid_mod = mk_mod("pymobiledevice3.remote.core_device.hid_service")
    hid_mod.HID_BUTTON_STATE_DOWN = 1
    hid_mod.HID_BUTTON_STATE_UP = 0
    hid_mod.IndigoHIDService = FakeIndigoHid
    if async_mode:
        hid_mod.UniversalHIDServiceService = FakeUniversalHid
        hid_mod.touch_session = fake_touch_session
        hid_mod.TOUCHSCREEN_STATE_CONTACT = 194
        hid_mod.TOUCHSCREEN_STATE_RELEASE = 2
        hid_mod.KEYBOARD_ATTACH_SETTLE_SECONDS = 0.0
    hid_mod.ASCII_TO_HID = {"a": (4, False), "A": (4, True), "b": (5, False), "v": (25, False)}
    hid_mod.KEY_LEFT_SHIFT = 225
    hid_mod.KEY_LEFT_CTRL = 224
    hid_mod.KEY_LEFT_ALT = 226
    hid_mod.KEY_LEFT_GUI = 227
    hid_mod.KEY_ENTER = 40
    hid_mod.KEY_ESC = 41
    hid_mod.KEY_BACKSPACE = 42
    hid_mod.KEY_TAB = 43
    hid_mod.KEY_SPACE = 44
    hid_mod.KEY_V = 25

    pb_mod = mk_mod("pymobiledevice3.remote.core_device.pasteboard_service")
    pb_mod.PasteboardService = FakePasteboard
    pb_mod.PasteboardContent = lambda items: items
    pb_mod.data_item = lambda uti, data: (uti, data)
    if async_mode:
        pb_mod.GENERAL_PASTEBOARD = "general"
        pb_mod.text_item = lambda text: {"text": text}

    app_mod = mk_mod("pymobiledevice3.remote.core_device.app_service")
    app_mod.AppServiceService = FakeAppService

    disp_mod = mk_mod("pymobiledevice3.remote.core_device.display_service")
    disp_mod.DisplayService = FakeDisplayService
    disp_mod.require_video_stream_support = lambda rsd: None
    disp_mod.is_media_in_use_error = lambda exc: "9022" in str(exc)

    if async_mode:
        cap_mod = mk_mod("pymobiledevice3.remote.core_device.screen_capture_service")
        cap_mod.ScreenCaptureService = FakeScreenCaptureService
        info_mod = mk_mod("pymobiledevice3.remote.core_device.device_info")
        info_mod.DeviceInfoService = FakeDeviceInfoService
        stream_mod = mk_mod("pymobiledevice3.remote.core_device.screen_stream")
        def fake_open_media_receiver(svc, rcvbuf_sizes, bind_port=0):
            events.append(("open_media_receiver", rcvbuf_sizes))
            t = FakeUdpTransport()
            return t, t.local_ip
        stream_mod.open_media_receiver = fake_open_media_receiver

    return events, state, udid, tunnel_mod


async def exercise(async_mode: bool):
    events, state, udid, tunnel_mod = install_fake_pmd3(async_mode)
    adapter = mod.CoreDeviceTransportAdapter()
    mgr = mod.DeviceBridgeManager(transport_adapter=adapter)

    devices = await adapter.list_devices()
    assert len(devices) == 1 and devices[0]["udid"] == udid, devices
    assert ("create_using_usbmux", udid, False) in events, events

    fg = await adapter.foreground_state(udid)
    assert fg["locked"] is False, fg
    if async_mode:
        # iOS 27 axAuditDaemon yields caption + platform_identifier without bundleId
        assert fg["bundleId"] is None, fg
        # Unlocked device with bundleId=None MUST pass sidecar guard (no deadlock!)
        await mgr._enforce_sidecar_foreground_guard(udid)
        # Only explicitly marked operator input may continue while locked.
        state["lockstate"] = {"deviceLocked": True}
        try:
            await mgr._enforce_sidecar_foreground_guard(udid)
            raise AssertionError("expected device_locked")
        except mod.BridgeError as exc:
            assert exc.code == "device_locked", exc.code
        await mgr._enforce_sidecar_foreground_guard(udid, operator_input=True)
        state["lockstate"] = {"deviceLocked": False}
    else:
        assert fg["bundleId"] == "com.apple.mobilesafari", fg

    png = await adapter.screenshot_png(udid)
    assert png.startswith(b"\x89PNG\r\n\x1a\n"), png

    elems = await adapter.ax_elements(udid, ax_include_frames=True)
    assert len(elems) == 1 and elems[0]["label"] == "Search", elems

    apps = await adapter.list_apps(udid)
    assert all(not a["blocked"] for a in apps), apps
    if async_mode:
        adapter.set_block_sensitive_apps(True)
        optin_apps = await adapter.list_apps(udid)
        assert any(a["bundleId"] == "viva.republica.toss" and a["blocked"] for a in optin_apps), optin_apps
        assert any(a["bundleId"] == "com.kakaobank.channel" and a["blocked"] for a in optin_apps), optin_apps
        adapter.set_block_sensitive_apps(False)

    icons = await adapter.springboard_icons(udid)
    assert icons["dock"] == ["com.apple.mobilephone"], icons

    assert all(not e[2] for e in events if e[0] == "create_using_usbmux")
    paired = await adapter.pair_wifi(udid, wifi_host="192.168.1.42")
    assert paired["paired"] is True, paired
    # The phone trusts this computer already: nothing asks for it again.
    assert all(not e[2] for e in events if e[0] == "create_using_usbmux"), events
    state["deny_pairing"] = True
    try:
        await adapter.pair_wifi(udid, wifi_host="192.168.1.43")
        raise AssertionError("denied pairing succeeded")
    except mod.BridgeError as exc:
        assert exc.code == "pairing_required"
        assert adapter.wifi_host_for(udid) == "192.168.1.42"
        assert events[-2:] == [("rp_lockdown_close", udid), ("lockdown_close", udid)]
    state["deny_pairing"] = False
    if async_mode:
        assert ("set_enable_wifi", True) in events, events
        assert ("rp_lockdown_create", udid) in events, events
        assert ("rp_lockdown_connect", True) in events, events
        assert ("rp_lockdown_close", udid) in events, events
        try:
            await adapter._ensure_rsd(udid, wifi_host="192.168.1.43")
            raise AssertionError("unexpected connection to a different address")
        except mod.BridgeError as exc:
            assert exc.code == "wifi_unavailable"
            assert udid not in adapter._rsds
        # Exercise Wi-Fi UserspaceRsdTunnel path with USE_USERSPACE_TUNNEL = True!
        wifi_fg = await adapter.foreground_state(udid)
        assert wifi_fg["locked"] is False, wifi_fg
        assert tunnel_mod.USE_USERSPACE_TUNNEL is True
        assert ("userspace_wifi_open", udid, "192.168.1.42") in events, events

    # Switch back to USB for HID + video stream tests
    adapter._wifi_hosts.pop(udid, None)
    await adapter.send_input(udid, {"type": "tap", "x": 0.5, "y": 0.5})
    await adapter.send_input(udid, {"type": "swipe", "x1": 0.2, "y1": 0.8, "x2": 0.2, "y2": 0.2, "durationMs": 80})
    await adapter.send_input(udid, {"type": "typeText", "text": "Ab"})
    await adapter.send_input(udid, {"type": "typeText", "text": "안녕"})
    if async_mode:
        # Verify ASCII fallback when PasteboardService temporarily fails
        state["pb_fail"] = True
        await adapter.send_input(udid, {"type": "typeText", "text": "Ab"})
        state["pb_fail"] = False
        # Verify live video streaming via open_media_receiver (NOT host UDP socket)
        frames = [f async for f in mgr.iter_stream_frames(udid, stream_fmt="hvcc")]
        assert len(frames) == 1 and frames[0].startswith(b"GHEV"), frames
        # Verify CoreDevice 9022 raised by svc.start_video_stream maps cleanly to BridgeError(409, sensor_conflict_9022)
        # AND emits a structured JSON WebSocket error frame (never raw HTTP/1.1 502 bytes on upgraded WS!)
        state["stream_9022"] = True
        try:
            async for _ in mgr.iter_stream_frames(udid, stream_fmt="hvcc"):
                pass
            raise AssertionError("expected sensor_conflict_9022 BridgeError")
        except mod.BridgeError as exc:
            assert exc.status == 409 and exc.code == "sensor_conflict_9022", (exc.status, exc.code)
        srv = mod.BridgeServer("test-token", "nonce-1", manager=mgr)
        with contextlib.redirect_stdout(mod.io.StringIO()):
            port = await srv.start()
        try:
            reader, writer = await asyncio.open_connection("127.0.0.1", port)
            req = (
                f"GET /devices/{udid}/stream.hevc?format=hvcc HTTP/1.1\r\n"
                "Host: 127.0.0.1\r\n"
                "Authorization: Bearer test-token\r\n"
                "Upgrade: websocket\r\n"
                "Connection: Upgrade\r\n"
                "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
                "Sec-WebSocket-Version: 13\r\n\r\n"
            ).encode("ascii")
            writer.write(req)
            await writer.drain()
            resp_head = await reader.readuntil(b"\r\n\r\n")
            assert resp_head.startswith(b"HTTP/1.1 101 Switching Protocols"), resp_head
            frame_head = await reader.readexactly(2)
            assert (frame_head[0] & 0x0F) == 0x01, f"expected WS text frame, got {frame_head!r}"
            plen = frame_head[1] & 0x7F
            if plen == 126:
                plen = struct.unpack("!H", await reader.readexactly(2))[0]
            ws_json = await reader.readexactly(plen)
            assert not ws_json.startswith(b"HTTP/"), ws_json
            err_obj = mod.json.loads(ws_json.decode("utf-8"))
            assert err_obj.get("ok") is False and err_obj.get("code") == "sensor_conflict_9022", err_obj
            close_head = await reader.readexactly(2)
            assert (close_head[0] & 0x0F) == 0x08, close_head
            writer.close()
            await writer.wait_closed()
        finally:
            srv.server.close()
            await srv.server.wait_closed()
        state["stream_9022"] = False
    else:
        await adapter.send_input(udid, {"type": "typeText", "text": "Ab", "strategy": "ascii_hid"})

    await adapter.send_input(udid, {"type": "keyPress", "key": "enter"})
    await adapter.send_input(udid, {"type": "button", "name": "home"})
    await adapter.launch_app(udid, "com.apple.mobilesafari")
    await adapter.stop_media_stream(udid, stop_all=True)
    await adapter.close_tunnel(udid)

    if async_mode:
        assert ("launch_app", "com.apple.mobilesafari", False) in events, events
        assert ("preferred_tunnel_open", udid, False) in events
        assert ("preferred_tunnel_close", udid) in events
        assert ("userspace_wifi_close", udid) in events
        assert ("capture_screenshot", "png") in events
        assert ("app_list_coredevice", True) in events
        assert ("get_lockstate", {"deviceLocked": False}) in events
        assert ("touch_session_enter", 1) in events
        assert ("touch_session_exit", 1) in events
        assert ("uhid_touch", 194, 32768, 32768, 257) in events
        assert ("uhid_touch", 2, 32768, 32768, 257) in events
        assert ("pb_set", [{"text": "Ab"}], "general") in events
        assert ("pb_set", [{"text": "안녕"}], "general") in events
        assert ("uhid_kbd", 42, [227, 25]) in events
        # Fallback ASCII typing sent Shift+'a' = [225, 4] and 'b' = [5]
        assert ("uhid_kbd", 42, [225, 4]) in events
        assert ("uhid_kbd", 42, [5]) in events
        assert ("open_media_receiver", (4 * 1024 * 1024, 1 * 1024 * 1024)) in events
        assert ("start_video_stream", "fd00::2", 55555, "fd00::1", False) in events
        assert ("udp_close", 55555) in events
    else:
        assert ("hid_send_touch", 0.5, 0.5) in events
        assert ("hid_send_swipe", 0.2, 0.2) in events
        assert ("hid_send_text", "Ab") in events


async def main():
    await exercise(async_mode=True)
    await exercise(async_mode=False)
    print("OK")

asyncio.run(main())
"#;

    let mut cmd = tokio::process::Command::new(python);
    cmd.args(["-c", harness, script_path.to_str().unwrap()])
        .stdin(std::process::Stdio::null());
    let output = goat2_engine_api::spawn_guard::tokio_output(&mut cmd)
        .await
        .expect("run python bridge_script async contract test");
    assert!(
        output.status.success(),
        "bridge_script async contract test failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "OK");
}

#[tokio::test]
async fn bridge_script_ax_highlight_bbox_recovery_ax_press_and_optin_sensitive_blocking() {
    let Some(python) = find_python310_for_test().await else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script_path = dir.path().join("bridge_script.py");
    std::fs::write(&script_path, EMBEDDED_BRIDGE_SCRIPT).unwrap();

    let harness = r#"
import asyncio, importlib.util, io, sys, types

spec = importlib.util.spec_from_file_location("bridge_script", sys.argv[1])
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)

# 1. Sensitive bundle preset includes real Toss iOS (com.vivarepublica.cash)
assert mod.is_bundle_blocked("com.vivarepublica.cash") is True
assert mod.is_bundle_blocked("com.vivarepublica.cash.widget") is True
assert mod.is_bundle_blocked("com.apple.mobilesafari") is False

# 2. Match OCR + AX does not falsely match zero-area AX against top-left status bar OCR,
#    but matches by normalized label instead.
ocr = [
    {"label": "9:41", "text": "9:41", "bbox": {"x": 0.01, "y": 0.01, "width": 0.04, "height": 0.02}, "center": [0.03, 0.02], "source": "ocr", "confidence": 0.99},
    {"label": "Confirm", "text": "Confirm", "bbox": {"x": 0.3, "y": 0.7, "width": 0.4, "height": 0.08}, "center": [0.5, 0.74], "source": "ocr", "confidence": 0.98},
]
ax = [
    {"label": "Confirm", "text": None, "role": "button", "bbox": {"x": 0.0, "y": 0.0, "width": 0.0, "height": 0.0}},
    {"label": "IconOnly", "text": None, "role": "button", "bbox": {"x": 0.0, "y": 0.0, "width": 0.0, "height": 0.0}},
]
merged = mod.match_ocr_and_ax_elements(ocr, ax)
confirm = next(e for e in merged if e["label"] == "Confirm")
assert confirm["source"] == "matched", confirm
assert confirm["center"] == [0.5, 0.74], confirm
icon_only = next(e for e in merged if e["label"] == "IconOnly")
assert icon_only["source"] == "ax", "zero-area unmatched AX must not steal (0.03, 0.02) status bar OCR"

# 3. Green-excess visual highlight bbox recovery (when Pillow is available in test python)
has_pil = importlib.util.find_spec("PIL") is not None
if has_pil:
    from PIL import Image, ImageDraw
    base = Image.new("RGB", (100, 200), (24, 24, 28))
    b_buf = io.BytesIO()
    base.save(b_buf, format="PNG")
    before_png = b_buf.getvalue()

    highlighted = base.copy()
    draw = ImageDraw.Draw(highlighted)
    # Draw green accessibility focus outline around x=20..59, y=40..79
    draw.rectangle([20, 40, 59, 79], outline=(30, 220, 90), width=3)
    a_buf = io.BytesIO()
    highlighted.save(a_buf, format="PNG")
    after_png = a_buf.getvalue()

    bbox = mod.extract_ax_highlight_bbox(before_png, after_png)
    assert bbox is not None, "expected recovered bbox"
    assert abs(bbox["x"] - 0.20) <= 0.02, bbox
    assert abs(bbox["y"] - 0.20) <= 0.02, bbox
    assert abs(bbox["width"] - 0.40) <= 0.02, bbox
    assert abs(bbox["height"] - 0.20) <= 0.02, bbox
    assert mod.extract_ax_highlight_bbox(before_png, before_png) is None
else:
    before_png = b"\x89PNG\r\n\x1a\n"
    after_png = b"\x89PNG\r\n\x1a\n"

# 4. Async ax_elements(ax_include_frames=True), ax_press, and opt-in block_sensitive_apps
async def run_async():
    events = []
    shots = [before_png, after_png]
    shot_idx = {"n": 0}

    class FakeElem:
        def __init__(self, caption):
            self.caption = caption
            self.element = f"raw:{caption}"

    class FakeAudit:
        def __init__(self, rsd):
            self.rsd = rsd
        async def __aenter__(self):
            return self
        async def __aexit__(self, *a):
            return None
        async def set_show_visuals(self, on):
            events.append(("show_visuals", bool(on)))
        async def iter_elements(self):
            yield FakeElem("Confirm")
            yield FakeElem("Cancel")
        async def perform_press(self, raw_elem):
            events.append(("perform_press", raw_elem))

    pmd3 = types.ModuleType("pymobiledevice3")
    services = types.ModuleType("pymobiledevice3.services")
    ax_mod = types.ModuleType("pymobiledevice3.services.accessibilityaudit")
    ax_mod.AccessibilityAudit = FakeAudit
    remote = types.ModuleType("pymobiledevice3.remote")
    core = types.ModuleType("pymobiledevice3.remote.core_device")
    app_mod = types.ModuleType("pymobiledevice3.remote.core_device.app_service")

    class FakeAppService:
        def __init__(self, rsd):
            self.rsd = rsd
        async def __aenter__(self):
            return self
        async def __aexit__(self, *a):
            return None
        async def launch_application(self, bundle_id, kill_existing=True):
            events.append(("launch", bundle_id, kill_existing))

    app_mod.AppServiceService = FakeAppService
    sys.modules["pymobiledevice3"] = pmd3
    sys.modules["pymobiledevice3.services"] = services
    sys.modules["pymobiledevice3.services.accessibilityaudit"] = ax_mod
    sys.modules["pymobiledevice3.remote"] = remote
    sys.modules["pymobiledevice3.remote.core_device"] = core
    sys.modules["pymobiledevice3.remote.core_device.app_service"] = app_mod

    adapter = mod.CoreDeviceTransportAdapter()
    async def fake_ensure_rsd(udid, wifi_host=None):
        return object()
    async def fake_shot(udid):
        idx = min(shot_idx["n"], len(shots) - 1)
        shot_idx["n"] += 1
        return shots[idx]
    async def fake_fg(udid):
        return {"bundleId": "com.vivarepublica.cash", "locked": False, "incomingCallDetected": False, "topBannerDetected": False}

    adapter._ensure_rsd = fake_ensure_rsd
    adapter.screenshot_png = fake_shot
    adapter.foreground_state = fake_fg

    udid = "00008140-001A2B3C4D5E6F7A"
    elems = await adapter.ax_elements(udid, ax_include_frames=True)
    assert ("show_visuals", True) in events and ("show_visuals", False) in events, events
    assert len(elems) == 2 and elems[0]["label"] == "Confirm", elems
    if has_pil:
        assert elems[0]["bbox"]["width"] > 0.3, elems[0]

    # ax_press via send_input (by label and by index)
    await adapter.send_input(udid, {"type": "axPress", "label": "confirm"})
    await adapter.send_input(udid, {"type": "axPress", "index": 1})
    assert ("perform_press", "raw:Confirm") in events, events
    assert ("perform_press", "raw:Cancel") in events, events
    try:
        await adapter.send_input(udid, {"type": "axPress", "label": "Missing"})
        raise AssertionError("expected 404 for missing AX element")
    except mod.BridgeError as exc:
        assert exc.status == 404 and exc.code == "not_found", (exc.status, exc.code)

    # DeviceBridgeManager default block_sensitive_apps=False allows Toss launch & foreground ax_press
    mgr = mod.DeviceBridgeManager(transport_adapter=adapter)
    assert mgr.block_sensitive_apps is False
    await mgr.launch_app(udid, "com.vivarepublica.cash")
    await mgr.send_input(udid, {"type": "axPress", "label": "Confirm"})
    assert ("launch", "com.vivarepublica.cash", False) in events, events

    # Opt-in block_sensitive_apps=True rejects both Toss launch and Toss foreground input
    mgr.set_block_sensitive_apps(True)
    for coro in (
        mgr.launch_app(udid, "com.vivarepublica.cash"),
        mgr.send_input(udid, {"type": "axPress", "label": "Confirm"}),
    ):
        try:
            await coro
            raise AssertionError("expected 403 blocked_bundle")
        except mod.BridgeError as exc:
            assert exc.status == 403 and exc.code == "blocked_bundle", (exc.status, exc.code)

asyncio.run(run_async())
print("OK")
"#;

    let mut cmd = tokio::process::Command::new(python);
    cmd.args(["-c", harness, script_path.to_str().unwrap()])
        .stdin(std::process::Stdio::null());
    let output = goat2_engine_api::spawn_guard::tokio_output(&mut cmd)
        .await
        .expect("run python ax highlight + ax_press + opt-in sensitive blocking test");
    assert!(
        output.status.success(),
        "python test failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "OK");
}

#[tokio::test]
async fn bridge_script_stream_disconnect_multi_viewer_and_rtcp_unittest() {
    python_unittest("test_bridge_script_stream.py").await;
}

#[tokio::test]
async fn bridge_script_pairing_records_and_tailnet_unittest() {
    python_unittest("test_bridge_script_pairing.py").await;
}

async fn python_unittest(name: &str) {
    let Some(python) = find_python310_for_test().await else {
        return;
    };
    let test_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/physical_ios")
        .join(name);
    let mut cmd = tokio::process::Command::new(python);
    cmd.args(["-B", test_path.to_str().unwrap(), "-v"])
        .stdin(std::process::Stdio::null());
    let output = goat2_engine_api::spawn_guard::tokio_output(&mut cmd)
        .await
        .expect("run python unittest");
    assert!(
        output.status.success(),
        "{name} failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[tokio::test]
async fn open_stream_viewer_serializes_concurrent_calls_and_aborts_on_concurrent_pause() {
    let backend = FakePhysicalIosBackend::new();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    {
        let mut s = backend.state.lock().unwrap();
        s.stream_ws_entered = Some(entered.clone());
        s.stream_ws_release = Some(release.clone());
    }
    let service = Arc::new(PhysicalIosService::new(backend.clone()));

    // Spawn two concurrent open_stream_viewer calls for the same UDID.
    let s1 = service.clone();
    let t1 = tokio::spawn(async move { s1.open_stream_viewer(UDID, None).await });
    entered.notified().await;

    let s2 = service.clone();
    let t2 = tokio::spawn(async move { s2.open_stream_viewer(UDID, None).await });
    // Give t2 plenty of scheduling turns to race into stream_ws_endpoint if unserialized.
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(
        backend.state.lock().unwrap().stream_ws_max_concurrent,
        1,
        "concurrent open_stream_viewer calls for the same UDID must be serialized"
    );

    // Release first, then release second once it enters.
    release.notify_one();
    let (_ep1, g1) = t1.await.unwrap().unwrap();
    entered.notified().await;
    release.notify_one();
    let (_ep2, g2) = t2.await.unwrap().unwrap();
    drop(g1);
    drop(g2);

    // Now verify concurrent pause aborts an in-flight open_stream_viewer cleanly.
    let s3 = service.clone();
    let t3 = tokio::spawn(async move { s3.open_stream_viewer(UDID, None).await });
    entered.notified().await;

    let s_pause = service.clone();
    let pause_task = tokio::spawn(async move { s_pause.pause(UDID).await });
    while !service.device_policy(UDID).paused {
        tokio::task::yield_now().await;
    }
    release.notify_one();

    let res = t3.await.unwrap();
    assert!(
        matches!(res, Err(PhysicalIosError::DevicePaused)),
        "expected DevicePaused when paused mid-open_stream_viewer"
    );
    pause_task.await.unwrap().unwrap();
    assert_eq!(service.active_viewers_for_test(UDID), 0);
}

#[test]
fn sidecar_wifi_hosts_bounded_and_poison_resilient() {
    let dir = tempfile::tempdir().unwrap();
    let backend = SidecarBackend::new(SidecarConfig {
        data_dir: dir.path().to_path_buf(),
        install_mjpeg_fallback: false,
        python_override: None,
        script_override: None,
        extra_env: vec![],
    })
    .unwrap();

    // Insert beyond cap (256) and verify map stays strictly bounded while retaining newest entries.
    for i in 0..300usize {
        let udid = format!("00008140-{i:016X}");
        let host = format!("192.168.{}.{}", (i / 250) + 1, (i % 250) + 1);
        backend.set_wifi_host_for_test(&udid, &host);
    }
    assert!(
        backend.wifi_hosts_len_for_test() <= 256,
        "wifi_hosts must be bounded to <= 256 entries, got {}",
        backend.wifi_hosts_len_for_test()
    );
    assert_eq!(
        backend.get_wifi_host_for_test(&format!("00008140-{:016X}", 299)),
        Some(format!("192.168.{}.{}", (299 / 250) + 1, (299 % 250) + 1))
    );
    assert_eq!(
        backend.get_wifi_host_for_test(&format!("00008140-{:016X}", 0)),
        None,
        "oldest entry must be evicted when capacity is exceeded"
    );

    // Poisoning the mutex must NOT panic subsequent reads or writes.
    backend.poison_wifi_hosts_for_test();
    backend.set_wifi_host_for_test(UDID, "192.168.1.77");
    assert_eq!(
        backend.get_wifi_host_for_test(UDID),
        Some("192.168.1.77".to_string())
    );
}

#[tokio::test]
async fn sidecar_install_command_timeout_kills_hung_child() {
    let Some(python) = find_python310_for_test().await else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let ready_file = dir.path().join("child.ready");
    let backend = SidecarBackend::new(SidecarConfig {
        data_dir: dir.path().to_path_buf(),
        install_mjpeg_fallback: false,
        python_override: None,
        script_override: None,
        extra_env: vec![],
    })
    .unwrap();

    let mut cmd = tokio::process::Command::new(python);
    cmd.args([
        "-c",
        "import pathlib, sys, time; pathlib.Path(sys.argv[1]).write_text('ok'); time.sleep(60)",
        ready_file.to_str().unwrap(),
    ]);
    // Ready-file gate ensures the fake child has started before the 150 ms deadline arms.
    let res = tokio::time::timeout(
        Duration::from_secs(12),
        backend.run_install_cmd_for_test(&mut cmd, Duration::from_millis(150), Some(&ready_file)),
    )
    .await
    .expect("sidecar install command must time out cleanly instead of hanging");
    assert!(
        ready_file.exists(),
        "fake child must have started before deadline fired"
    );
    assert_eq!(res.unwrap_err(), PhysicalIosError::Timeout);
    assert_eq!(
        backend.starting_children_len_for_test(),
        0,
        "timed-out installer child must be killed and reaped"
    );

    // Verify fast-succeeding install commands still complete cleanly under timeout.
    let mut ok_cmd = tokio::process::Command::new(python);
    ok_cmd.args(["-c", "import sys; sys.exit(0)"]);
    let status = backend
        .run_install_cmd_for_test(&mut ok_cmd, Duration::from_secs(10), None)
        .await
        .expect("fast command should succeed");
    assert!(status.success());
    assert_eq!(backend.starting_children_len_for_test(), 0);
}

#[test]
fn sidecar_normalizes_dom_special_keys_modifiers_buttons_and_stream_formats() {
    for (input, expected) in [
        ("ArrowUp", "up"),
        ("ArrowDown", "down"),
        ("ArrowLeft", "left"),
        ("ArrowRight", "right"),
        ("Enter", "enter"),
        ("Return", "enter"),
        ("NumpadEnter", "enter"),
        ("\n", "enter"),
        ("Backspace", "backspace"),
        ("Escape", "escape"),
        ("Esc", "escape"),
        ("Tab", "tab"),
        ("\t", "tab"),
        (" ", "space"),
        ("Space", "space"),
        ("Spacebar", "space"),
        ("Delete", "delete"),
        ("ForwardDelete", "delete"),
        ("Home", "home"),
        ("End", "end"),
        ("PageUp", "pageup"),
        ("PageDown", "pagedown"),
        ("VolumeUp", "volume-up"),
        ("AudioVolumeDown", "volume-down"),
        ("AudioVolumeMute", "mute"),
        ("Lock", "lock"),
        ("Power", "lock"),
        ("Siri", "siri"),
        ("F12", "f12"),
        ("a", "a"),
    ] {
        assert_eq!(normalize_hid_key(input), expected, "key={input:?}");
    }

    assert_eq!(normalize_hid_modifier("Meta"), "command");
    assert_eq!(normalize_hid_modifier("Control"), "ctrl");
    assert_eq!(normalize_hid_modifier("Option"), "alt");
    assert_eq!(normalize_hid_modifier("ShiftLeft"), "shift");

    assert_eq!(normalize_hardware_button("Home"), Some("home"));
    assert_eq!(normalize_hardware_button("VolumeUp"), Some("volume-up"));
    assert_eq!(
        normalize_hardware_button("AudioVolumeDown"),
        Some("volume-down")
    );
    assert_eq!(normalize_hardware_button("Power"), Some("lock"));
    assert_eq!(normalize_hardware_button("Mute"), Some("mute"));
    assert_eq!(normalize_hardware_button("UnknownButton"), None);

    match normalize_physical_input_command(PhysicalInputCommand::KeyPress {
        key: "ArrowUp".into(),
        modifiers: vec!["Meta".into(), "Shift".into()],
    }) {
        PhysicalInputCommand::KeyPress { key, modifiers } => {
            assert_eq!(key, "up");
            assert_eq!(modifiers, vec!["command", "shift"]);
        }
        other => panic!("unexpected variant: {other:?}"),
    }

    match normalize_physical_input_command(PhysicalInputCommand::Button {
        name: "AudioVolumeUp".into(),
    }) {
        PhysicalInputCommand::Button { name } => assert_eq!(name, "volume-up"),
        other => panic!("unexpected variant: {other:?}"),
    }

    assert_eq!(normalize_stream_format(None).unwrap(), "hvcc");
    assert_eq!(normalize_stream_format(Some("")).unwrap(), "hvcc");
    assert_eq!(normalize_stream_format(Some("HVCC")).unwrap(), "hvcc");
    assert_eq!(normalize_stream_format(Some("annexb")).unwrap(), "annexb");
    assert_eq!(normalize_stream_format(Some("MJPEG")).unwrap(), "mjpeg");
    assert_eq!(
        normalize_stream_format(Some("bogus")),
        Err(PhysicalIosError::InvalidInput(
            "Unsupported stream format".into()
        ))
    );
}

#[tokio::test]
async fn untrusted_device_stream_reports_pairing_and_an_older_ios_is_not_refused_by_version() {
    let Some(python) = find_python310_for_test().await else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("bridge_script.py");
    let mut devices = json!(FakeState::default().devices);
    devices[0]["pairingRequired"] = json!(true);
    devices[0]["iosVersion"] = json!("");
    devices[1]["udid"] = json!("ABCD");
    devices[1]["iosVersion"] = json!("26.4");
    let fixture = format!(
        "async def discovery(self):\n    return json.loads(r'{devices}')\nDeviceBridgeManager.list_devices = discovery\n"
    );
    let entry = "if __name__ == '__main__':";
    std::fs::write(
        &script,
        EMBEDDED_BRIDGE_SCRIPT.replace(entry, &(fixture + entry)),
    )
    .unwrap();
    let backend = Arc::new(
        SidecarBackend::new(SidecarConfig {
            data_dir: dir.path().to_path_buf(),
            install_mjpeg_fallback: false,
            python_override: Some(python.into()),
            script_override: Some(script),
            extra_env: vec![],
        })
        .unwrap(),
    );
    let service = PhysicalIosService::new(backend.clone());
    let devices = service.list_devices().await.unwrap();
    let untrusted = service.open_stream_viewer(UDID, None).await.err();
    let older = service.open_stream_viewer("ABCD", None).await.err();
    backend.stop_sidecar().await.unwrap();
    assert_eq!(devices.len(), 2);
    assert_eq!(untrusted, Some(PhysicalIosError::PairingRequired));
    assert_eq!(
        older, None,
        "the iOS version alone never refuses live video"
    );
}

#[tokio::test]
async fn sidecar_stream_ws_endpoint_with_format_preserves_default_and_supports_annexb() {
    let Some(python) = find_python310_for_test().await else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("bridge_script.py");
    std::fs::write(&script, EMBEDDED_BRIDGE_SCRIPT).unwrap();
    let backend = SidecarBackend::new(SidecarConfig {
        data_dir: dir.path().to_path_buf(),
        install_mjpeg_fallback: false,
        python_override: Some(python.into()),
        script_override: Some(script),
        extra_env: vec![],
    })
    .unwrap();

    let default_ep = backend.stream_ws_endpoint(UDID).await.unwrap();
    assert!(
        default_ep
            .url
            .ends_with(&format!("/devices/{UDID}/stream.hevc")),
        "default endpoint must omit format query (GHEV hvcc default): {}",
        default_ep.url
    );

    let hvcc_ep = backend
        .stream_ws_endpoint_with_format(UDID, Some("hvcc"))
        .await
        .unwrap();
    assert!(
        hvcc_ep
            .url
            .ends_with(&format!("/devices/{UDID}/stream.hevc")),
        "hvcc endpoint should match default URL: {}",
        hvcc_ep.url
    );

    let annexb_ep = backend
        .stream_ws_endpoint_with_format(UDID, Some("annexb"))
        .await
        .unwrap();
    assert!(
        annexb_ep
            .url
            .ends_with(&format!("/devices/{UDID}/stream.hevc?format=annexb")),
        "annexb endpoint must pass ?format=annexb: {}",
        annexb_ep.url
    );

    let bad = backend
        .stream_ws_endpoint_with_format(UDID, Some("invalid"))
        .await;
    assert!(matches!(bad, Err(PhysicalIosError::InvalidInput(_))));

    backend.stop_sidecar().await.unwrap();
}

fn keep_awake_calls(backend: &FakePhysicalIosBackend) -> Vec<(String, bool)> {
    backend.state.lock().unwrap().keep_awake_calls.clone()
}

fn idle_cfg() -> IdleReclaimConfig {
    IdleReclaimConfig {
        idle_sleep_after: Duration::from_secs(45),
        stop_media_timeout: Duration::from_secs(2),
        tunnel_close_after: Duration::from_secs(300),
    }
}

/// GAP-3: a viewed phone stays awake even read-only; pause, idle sleep and shutdown release it.
#[tokio::test]
async fn keep_awake_holds_while_viewed_read_only_and_releases_on_pause_idle_and_shutdown() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::with_config(backend.clone(), idle_cfg(), vec![]);
    assert!(
        !service.device_policy(UDID).allow_control,
        "read-only by default"
    );

    let (_ep, viewer) = service.open_stream_viewer(UDID, None).await.unwrap();
    assert!(service.keep_awake_active(UDID));
    assert_eq!(keep_awake_calls(&backend), vec![(UDID.to_owned(), true)]);
    let (_ep2, viewer2) = service
        .open_stream_viewer(UDID, Some("hvcc"))
        .await
        .unwrap();
    assert_eq!(keep_awake_calls(&backend).len(), 1, "already holding");

    service.pause(UDID).await.unwrap();
    assert!(!service.keep_awake_active(UDID));
    assert_eq!(
        keep_awake_calls(&backend).last().unwrap(),
        &(UDID.to_owned(), false)
    );
    assert!(matches!(
        service.open_stream_viewer(UDID, None).await,
        Err(PhysicalIosError::DevicePaused)
    ));
    assert_eq!(
        keep_awake_calls(&backend).len(),
        2,
        "paused: never restarted"
    );
    drop((viewer, viewer2));

    service.resume(UDID).await.unwrap();
    let (_ep3, viewer3) = service.open_stream_viewer(UDID, None).await.unwrap();
    assert!(service.keep_awake_active(UDID));
    drop(viewer3);
    let report = service
        .reclaim_idle_at(Instant::now() + Duration::from_secs(46))
        .await;
    assert_eq!(report.slept.len(), 1);
    assert!(!service.keep_awake_active(UDID));
    assert_eq!(
        keep_awake_calls(&backend).last().unwrap(),
        &(UDID.to_owned(), false)
    );

    let (_ep4, _viewer4) = service.open_stream_viewer(UDID, None).await.unwrap();
    assert!(service.keep_awake_active(UDID));
    service.shutdown().await;
    assert!(!service.keep_awake_active(UDID));
    assert_eq!(
        keep_awake_calls(&backend).last().unwrap(),
        &(UDID.to_owned(), false)
    );
}

/// A sidecar that cannot hold keep-awake is reported truthfully and not re-probed per action.
#[tokio::test]
async fn keep_awake_failure_is_reported_and_backed_off() {
    let backend = FakePhysicalIosBackend::new();
    backend.state.lock().unwrap().keep_awake_ok = false;
    let service = PhysicalIosService::with_config(backend.clone(), idle_cfg(), vec![]);
    let (_ep, _viewer) = service.open_stream_viewer(UDID, None).await.unwrap();
    assert!(!service.keep_awake_active(UDID));
    let (_ep2, _viewer2) = service.open_stream_viewer(UDID, None).await.unwrap();
    assert_eq!(keep_awake_calls(&backend), vec![(UDID.to_owned(), true)]);
}

/// Wave-2 P1: with the stream view gone (window minimized, thread switched) an open thread
/// session keeps keep-awake and the tunnel; once the session closes, idle reclaim releases.
#[tokio::test]
async fn open_session_protects_keep_awake_and_tunnel_without_viewers() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::with_config(backend.clone(), idle_cfg(), vec![]);
    let (_ep, viewer) = service.open_stream_viewer(UDID, None).await.unwrap();
    drop(viewer);
    let protected = std::collections::HashSet::from([UDID.to_owned()]);
    let t0 = Instant::now();
    let r = service
        .reclaim_idle_at_protecting(t0 + Duration::from_secs(60), &protected)
        .await;
    assert!(r.slept.is_empty() && r.closed_tunnels.is_empty() && !r.stopped_sidecar);
    let r = service
        .reclaim_idle_at_protecting(t0 + Duration::from_secs(400), &protected)
        .await;
    assert!(r.slept.is_empty() && r.closed_tunnels.is_empty() && !r.stopped_sidecar);
    assert!(service.keep_awake_active(UDID));
    assert!(
        keep_awake_calls(&backend)
            .iter()
            .all(|(_, enabled)| *enabled),
        "never released while the session is open (only revalidating starts)"
    );
    assert!(
        !backend
            .calls()
            .contains(&BackendCall::CloseTunnel(UDID.into()))
    );

    let r = service.reclaim_idle_at(t0 + Duration::from_secs(60)).await;
    assert_eq!(r.slept.len(), 1);
    assert!(!service.keep_awake_active(UDID));
    assert_eq!(
        keep_awake_calls(&backend).last().unwrap(),
        &(UDID.to_owned(), false)
    );
}

/// GAP-9: input carries the orientation the coordinates refer to: explicit request first,
/// else the last observation's orientation, else portrait.
#[tokio::test]
async fn actions_forward_explicit_or_observed_orientation_to_backend() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend.clone());
    service.set_control_mode(UDID, true).await.unwrap();
    let orientations = || backend.state.lock().unwrap().input_orientations.clone();

    service
        .send_input(UDID, "agent", PhysicalInputCommand::Tap { x: 0.5, y: 0.5 })
        .await
        .unwrap();
    assert_eq!(orientations().last(), Some(&Orientation::Portrait));

    service
        .execute_action(
            UDID,
            "agent",
            PhysicalActionRequest {
                command: PhysicalInputCommand::Tap { x: 0.4, y: 0.6 },
                expected_observation_id: None,
                control_lease_id: None,
                call_guard: true,
                banner_guard: false,
                observe_after: false,
                settle_before_observe: false,
                observe_options: None,
                orientation: Some(Orientation::LandscapeRight),
            },
        )
        .await
        .unwrap();
    assert_eq!(orientations().last(), Some(&Orientation::LandscapeRight));

    service
        .observe(UDID, ObserveOptions::default())
        .await
        .unwrap();
    service
        .observations
        .lock()
        .unwrap()
        .get_mut(UDID)
        .unwrap()
        .geometry
        .orientation = Orientation::LandscapeLeft;
    service
        .send_input(UDID, "agent", PhysicalInputCommand::Tap { x: 0.5, y: 0.5 })
        .await
        .unwrap();
    assert_eq!(orientations().last(), Some(&Orientation::LandscapeLeft));
    assert_eq!(Orientation::LandscapeLeft.hid_rotation(), "rot270");
    assert_eq!(Orientation::LandscapeRight.hid_rotation(), "rot90");
}

/// GAP-1: invalid formats are refused before any device work; a backend that only speaks hvcc
/// refuses annexb instead of silently serving hvcc.
#[tokio::test]
async fn open_stream_viewer_validates_format_before_device_work() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend.clone());
    assert!(matches!(
        service.open_stream_viewer(UDID, Some("h264")).await,
        Err(PhysicalIosError::InvalidInput(_))
    ));
    assert!(backend.calls().is_empty());
    assert!(keep_awake_calls(&backend).is_empty());
    assert!(matches!(
        service.open_stream_viewer(UDID, Some("annexb")).await,
        Err(PhysicalIosError::InvalidInput(_))
    ));
    assert!(service.open_stream_viewer(UDID, Some("HVCC")).await.is_ok());
}

/// Review P2: a sidecar that dropped its RSD (and keep-awake) is noticed: a confirmation older
/// than 15 s is re-checked on the next activity instead of trusted forever.
#[tokio::test]
async fn stale_keep_awake_confirmation_is_revalidated_on_activity() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::with_config(backend.clone(), idle_cfg(), vec![]);
    let (_ep, _viewer) = service.open_stream_viewer(UDID, None).await.unwrap();
    let t0 = Instant::now();
    assert!(
        service
            .idle
            .engage_keep_awake_at(UDID, backend.clone(), t0)
            .await
    );
    let calls = keep_awake_calls(&backend).len();
    assert!(
        service
            .idle
            .engage_keep_awake_at(UDID, backend.clone(), t0 + Duration::from_secs(5))
            .await
    );
    assert_eq!(
        keep_awake_calls(&backend).len(),
        calls,
        "fresh confirmation is trusted"
    );
    backend.state.lock().unwrap().keep_awake_ok = false;
    assert!(
        !service
            .idle
            .engage_keep_awake_at(UDID, backend.clone(), t0 + Duration::from_secs(16))
            .await
    );
    assert_eq!(keep_awake_calls(&backend).len(), calls + 1);
    assert!(!service.keep_awake_active(UDID));
}

/// Review round 2 P2: an idle open viewer (no actions) still revalidates keep-awake from the
/// periodic reclaim pass.
#[tokio::test]
async fn reclaim_pass_revalidates_keep_awake_for_an_idle_open_viewer() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::with_config(backend.clone(), idle_cfg(), vec![]);
    let (_ep, _viewer) = service.open_stream_viewer(UDID, None).await.unwrap();
    assert!(service.keep_awake_active(UDID));
    let calls = keep_awake_calls(&backend).len();
    let report = service
        .reclaim_idle_at(Instant::now() + Duration::from_secs(5))
        .await;
    assert!(report.slept.is_empty());
    assert_eq!(
        keep_awake_calls(&backend).len(),
        calls,
        "fresh: no extra start"
    );
    backend.state.lock().unwrap().keep_awake_ok = false;
    service
        .reclaim_idle_at(Instant::now() + Duration::from_secs(20))
        .await;
    assert_eq!(keep_awake_calls(&backend).len(), calls + 1);
    assert!(
        !service.keep_awake_active(UDID),
        "the dropped keep-awake is noticed"
    );
}

#[test]
fn physical_live_touch_validation_and_edge_button_normalization() {
    assert_eq!(
        normalize_hardware_button("app-switcher"),
        Some("app-switcher")
    );
    assert_eq!(
        normalize_hardware_button("AppSwitcher"),
        Some("app-switcher")
    );
    assert_eq!(
        normalize_hardware_button("control-center"),
        Some("control-center")
    );
    assert_eq!(
        normalize_hardware_button("ControlCenter"),
        Some("control-center")
    );
    assert_eq!(
        normalize_hardware_button("notification-center"),
        Some("notification-center")
    );
    assert_eq!(
        normalize_hardware_button("NotificationCenter"),
        Some("notification-center")
    );
    for bad_xy in [
        (f64::NAN, 0.5),
        (0.5, f64::INFINITY),
        (-0.01, 0.5),
        (0.5, 1.01),
    ] {
        assert!(
            PhysicalLiveTouchEvent::TouchBegin {
                contact_id: 0,
                x: bad_xy.0,
                y: bad_xy.1,
                orientation: None,
                edge: None,
            }
            .validate()
            .is_err()
        );
        assert!(
            PhysicalLiveTouchEvent::TouchMove {
                contact_id: 0,
                x: bad_xy.0,
                y: bad_xy.1,
                orientation: None,
            }
            .validate()
            .is_err()
        );
        assert!(
            PhysicalLiveTouchEvent::TouchEnd {
                contact_id: 0,
                x: bad_xy.0,
                y: bad_xy.1,
                orientation: None,
            }
            .validate()
            .is_err()
        );
    }
    assert!(
        PhysicalLiveTouchEvent::TouchBegin {
            contact_id: 0,
            x: 0.5,
            y: 0.5,
            orientation: None,
            edge: Some("diagonal".into()),
        }
        .validate()
        .is_err()
    );
    assert!(
        PhysicalLiveTouchEvent::TouchBegin {
            contact_id: 0,
            x: 0.5,
            y: 0.99,
            orientation: None,
            edge: Some("bottom".into()),
        }
        .validate()
        .is_ok()
    );
    let resolved = resolve_action_command(
        PhysicalInputCommand::Button {
            name: "ControlCenter".into(),
        },
        None,
        false,
        &[],
    )
    .unwrap();
    match resolved {
        PhysicalInputCommand::Button { name } => assert_eq!(name, "control-center"),
        other => panic!("unexpected command: {other:?}"),
    }
    assert!(
        resolve_action_command(
            PhysicalInputCommand::Button {
                name: "UnknownButton".into(),
            },
            None,
            false,
            &[],
        )
        .is_err()
    );
}

#[tokio::test]
async fn live_touch_checks_foreground_fresh_on_begin_and_never_polls_on_move_or_end() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend.clone());
    service.set_control_mode(UDID, true).await.unwrap();
    backend.clear_calls();

    let t0 = Instant::now();
    let agent_epoch = service.agent_revocation_epoch();

    // First drag: touchBegin fetches foreground_state once; 5x touchMove + touchEnd do 0 fetches.
    service
        .send_live_touch_at_epoch(
            UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchBegin {
                contact_id: 0,
                x: 0.5,
                y: 0.8,
                orientation: None,
                edge: None,
            },
            t0,
            agent_epoch,
            None,
        )
        .await
        .unwrap();
    for i in 1..=5 {
        service
            .send_live_touch_at_epoch(
                UDID,
                "operator",
                PhysicalLiveTouchEvent::TouchMove {
                    contact_id: 0,
                    x: 0.5,
                    y: 0.8 - (i as f64) * 0.05,
                    orientation: None,
                },
                t0 + Duration::from_millis(16 * i),
                agent_epoch,
                None,
            )
            .await
            .unwrap();
    }
    service
        .send_live_touch_at_epoch(
            UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchEnd {
                contact_id: 0,
                x: 0.5,
                y: 0.5,
                orientation: None,
            },
            t0 + Duration::from_millis(96),
            agent_epoch,
            None,
        )
        .await
        .unwrap();

    let fg_calls = |calls: &[BackendCall]| {
        calls
            .iter()
            .filter(|c| matches!(c, BackendCall::ForegroundState(_)))
            .count()
    };
    assert_eq!(fg_calls(&backend.calls()), 1);

    // Second gesture: touchBegin performs a fresh foreground_state check; touchCancel does 0 fetches.
    service
        .send_live_touch_at_epoch(
            UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchBegin {
                contact_id: 0,
                x: 0.4,
                y: 0.4,
                orientation: None,
                edge: None,
            },
            t0 + Duration::from_millis(120),
            agent_epoch,
            None,
        )
        .await
        .unwrap();
    service
        .send_live_touch_at_epoch(
            UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchCancel { contact_id: 0 },
            t0 + Duration::from_millis(136),
            agent_epoch,
            None,
        )
        .await
        .unwrap();
    assert_eq!(fg_calls(&backend.calls()), 2);

    // Start a third gesture, then pause + resume clears active touches so stale move fails.
    service
        .send_live_touch_at_epoch(
            UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchBegin {
                contact_id: 0,
                x: 0.4,
                y: 0.4,
                orientation: None,
                edge: None,
            },
            t0 + Duration::from_millis(150),
            agent_epoch,
            None,
        )
        .await
        .unwrap();
    assert_eq!(fg_calls(&backend.calls()), 3);

    service.pause(UDID).await.unwrap();
    service.resume(UDID).await.unwrap();
    let stale_move = service
        .send_live_touch_at_epoch(
            UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchMove {
                contact_id: 0,
                x: 0.4,
                y: 0.3,
                orientation: None,
            },
            t0 + Duration::from_millis(170),
            agent_epoch,
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(stale_move, PhysicalIosError::InvalidInput(_)));

    // Locked / incoming call fail closed immediately on begin and refuse follow-up moves.
    backend.set_foreground(ForegroundState {
        bundle_id: Some("com.apple.springboard".into()),
        locked: true,
        incoming_call_detected: false,
        top_banner_detected: false,
        observed_bundle_ids: vec![],
    });
    let locked_err = service
        .send_live_touch_at_epoch(
            UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchBegin {
                contact_id: 0,
                x: 0.5,
                y: 0.5,
                orientation: None,
                edge: None,
            },
            t0 + Duration::from_millis(180),
            agent_epoch,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(locked_err, PhysicalIosError::DeviceLocked);
    assert!(
        service
            .send_live_touch_at_epoch(
                UDID,
                "operator",
                PhysicalLiveTouchEvent::TouchMove {
                    contact_id: 0,
                    x: 0.5,
                    y: 0.4,
                    orientation: None,
                },
                t0 + Duration::from_millis(196),
                agent_epoch,
                None,
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn input_ticket_authorizes_live_touch_ws_revokes_immediately_and_keeps_ws_ticket_403() {
    let backend = FakePhysicalIosBackend::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let service = Arc::new(PhysicalIosService::new(backend.clone()));
    let guard = HttpGuard::new(HttpGuardConfig::base(Some(port), true));
    let media_tickets = MediaTicketStore::default();
    let state = PhysicalIosProxyState::new(
        service.clone(),
        guard,
        media_tickets.clone(),
        OP_TOKEN.into(),
        Some(AGENT_TOKEN.into()),
    )
    .expect("valid proxy credentials");
    let input_tickets = state.input_tickets().clone();
    let app = router(state);
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let base = format!("http://127.0.0.1:{port}");
    let http = test_http();

    service.set_control_mode(UDID, true).await.unwrap();

    // Agent token is REFUSED (403 operator_only) on POST /input-ticket.
    let agent_res = http
        .post(format!("{base}/api/device/physical-ios/input-ticket"))
        .header("Origin", "goat2://app")
        .bearer_auth(AGENT_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(agent_res.status(), StatusCode::FORBIDDEN);

    // Operator without Origin is REFUSED (403).
    let no_origin = http
        .post(format!("{base}/api/device/physical-ios/input-ticket"))
        .bearer_auth(OP_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(no_origin.status(), StatusCode::FORBIDDEN);

    // Operator with allowed Origin mints a 45s single-use UDID-bound input ticket.
    let minted_res = http
        .post(format!("{base}/api/device/physical-ios/input-ticket"))
        .header("Origin", "goat2://app")
        .bearer_auth(OP_TOKEN)
        .json(&json!({"udid": UDID}))
        .send()
        .await
        .unwrap();
    assert_eq!(minted_res.status(), StatusCode::OK);
    let body: Value = minted_res.json().await.unwrap();
    assert_eq!(body["ok"], true);
    let input_ticket = body["ticket"].as_str().unwrap().to_owned();
    assert!(body["expiresAtMs"].as_u64().unwrap() > 0);
    assert_eq!(body["expiresInSecs"].as_u64(), Some(45));

    // MediaTicket (wsTicket) STILL gets 403 on /input WS, and 401 if presented as ?inputTicket.
    let media_ticket = media_tickets.mint(Some("goat2://app".into())).unwrap();
    let mut media_ws_req = format!(
        "ws://127.0.0.1:{port}/api/device/physical-ios/{UDID}/input?wsTicket={}",
        media_ticket.ticket
    )
    .into_client_request()
    .unwrap();
    media_ws_req
        .headers_mut()
        .insert("Origin", "goat2://app".parse().unwrap());
    let media_err = tokio_tungstenite::connect_async(media_ws_req)
        .await
        .unwrap_err();
    assert!(media_err.to_string().contains("403"));

    let mut swapped_ws_req = format!(
        "ws://127.0.0.1:{port}/api/device/physical-ios/{UDID}/input?inputTicket={}",
        media_ticket.ticket
    )
    .into_client_request()
    .unwrap();
    swapped_ws_req
        .headers_mut()
        .insert("Origin", "goat2://app".parse().unwrap());
    let swapped_err = tokio_tungstenite::connect_async(swapped_ws_req)
        .await
        .unwrap_err();
    assert!(swapped_err.to_string().contains("401"));

    // inputTicket cannot be used on non-/input routes like resume or devices.
    let resume_res = http
        .post(format!(
            "{base}/api/device/physical-ios/{UDID}/resume?inputTicket={input_ticket}"
        ))
        .header("Origin", "goat2://app")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(resume_res.status(), StatusCode::UNAUTHORIZED);

    // Connect /input WS with inputTicket + allowed Origin and run live touchBegin -> 5x touchMove -> touchEnd.
    let mut ws_req = format!(
        "ws://127.0.0.1:{port}/api/device/physical-ios/{UDID}/input?inputTicket={input_ticket}"
    )
    .into_client_request()
    .unwrap();
    ws_req
        .headers_mut()
        .insert("Origin", "goat2://app".parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_req)
        .await
        .expect("inputTicket authorizes /input WS");

    backend.clear_calls();
    for frame in [
        json!({"type": "touchBegin", "contactId": 0, "x": 0.5, "y": 0.7}),
        json!({"type": "touchMove", "contactId": 0, "x": 0.5, "y": 0.65}),
        json!({"type": "touchMove", "contactId": 0, "x": 0.5, "y": 0.60}),
        json!({"type": "touchMove", "contactId": 0, "x": 0.5, "y": 0.55}),
        json!({"type": "touchMove", "contactId": 0, "x": 0.5, "y": 0.50}),
        json!({"type": "touchMove", "contactId": 0, "x": 0.5, "y": 0.45}),
        json!({"type": "touchEnd", "contactId": 0, "x": 0.5, "y": 0.40}),
    ] {
        ws.send(TungMsg::Text(frame.to_string().into()))
            .await
            .unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let TungMsg::Text(txt) = reply else {
            panic!("expected text reply, got {reply:?}");
        };
        let parsed: Value = serde_json::from_str(&txt).unwrap();
        assert_eq!(parsed["ok"], true, "frame {frame} failed: {parsed}");
    }
    let fg_count = backend
        .calls()
        .iter()
        .filter(|c| matches!(c, BackendCall::ForegroundState(_)))
        .count();
    assert_eq!(
        fg_count, 1,
        "default mode live touch must only call foreground_state on begin, never on move/end"
    );

    // Revoking the input ticket closes the open /input WS immediately.
    assert!(input_tickets.revoke(&input_ticket));
    let closed = tokio::time::timeout(Duration::from_secs(2), ws.next()).await;
    assert!(
        matches!(
            closed,
            Ok(None) | Ok(Some(Ok(TungMsg::Close(_)))) | Ok(Some(Err(_)))
        ),
        "revoking inputTicket must close /input WS immediately, got {closed:?}"
    );

    server_task.abort();
}

/// R2-A Test #4a: TouchBegin ALWAYS performs a fresh foreground_state check so locking the
/// device, receiving an incoming call, or entering a blocked bundle immediately after a gesture
/// fails closed on the very next TouchBegin (zero 1500ms bypass window), while 5x TouchMove +
/// TouchEnd in an active gesture make 0 foreground_state calls.
#[tokio::test]
async fn live_touch_rejects_immediately_on_lock_call_or_blocked_bundle_after_gesture() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend.clone());
    service.set_control_mode(UDID, true).await.unwrap();
    service.set_block_sensitive_apps(true);
    backend.clear_calls();

    let t0 = Instant::now();
    let agent_epoch = service.agent_revocation_epoch();

    // Gesture 1: 1 TouchBegin + 5 TouchMove + 1 TouchEnd -> exactly 1 foreground_state call.
    service
        .send_live_touch_at_epoch(
            UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchBegin {
                contact_id: 0,
                x: 0.5,
                y: 0.8,
                orientation: None,
                edge: None,
            },
            t0,
            agent_epoch,
            None,
        )
        .await
        .unwrap();
    for i in 1..=5 {
        service
            .send_live_touch_at_epoch(
                UDID,
                "operator",
                PhysicalLiveTouchEvent::TouchMove {
                    contact_id: 0,
                    x: 0.5,
                    y: 0.8 - (i as f64) * 0.05,
                    orientation: None,
                },
                t0 + Duration::from_millis(16 * i),
                agent_epoch,
                None,
            )
            .await
            .unwrap();
    }
    service
        .send_live_touch_at_epoch(
            UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchEnd {
                contact_id: 0,
                x: 0.5,
                y: 0.5,
                orientation: None,
            },
            t0 + Duration::from_millis(96),
            agent_epoch,
            None,
        )
        .await
        .unwrap();

    let fg_count = || {
        backend
            .calls()
            .iter()
            .filter(|c| matches!(c, BackendCall::ForegroundState(_)))
            .count()
    };
    assert_eq!(
        fg_count(),
        1,
        "1 TouchBegin + 5 TouchMove + 1 TouchEnd -> 1 fg check"
    );

    // Immediately (t0 + 110ms, well inside old 1500ms cache): lock device -> DeviceLocked!
    backend.set_foreground(ForegroundState {
        bundle_id: Some("com.apple.springboard".into()),
        locked: true,
        incoming_call_detected: false,
        top_banner_detected: false,
        observed_bundle_ids: vec![],
    });
    let err_locked = service
        .send_live_touch_at_epoch(
            UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchBegin {
                contact_id: 0,
                x: 0.5,
                y: 0.5,
                orientation: None,
                edge: None,
            },
            t0 + Duration::from_millis(110),
            agent_epoch,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err_locked, PhysicalIosError::DeviceLocked);

    // Immediately: incoming call -> IncomingCallActive!
    backend.set_foreground(ForegroundState {
        bundle_id: Some("com.apple.mobilesafari".into()),
        locked: false,
        incoming_call_detected: true,
        top_banner_detected: false,
        observed_bundle_ids: vec![],
    });
    let err_call = service
        .send_live_touch_at_epoch(
            UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchBegin {
                contact_id: 0,
                x: 0.5,
                y: 0.5,
                orientation: None,
                edge: None,
            },
            t0 + Duration::from_millis(120),
            agent_epoch,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err_call, PhysicalIosError::IncomingCallActive);

    // Immediately: blocked bundle -> BlockedBundle!
    backend.set_foreground(ForegroundState {
        bundle_id: Some("com.apple.Passbook".into()),
        locked: false,
        incoming_call_detected: false,
        top_banner_detected: false,
        observed_bundle_ids: vec![],
    });
    let err_blocked = service
        .send_live_touch_at_epoch(
            UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchBegin {
                contact_id: 0,
                x: 0.5,
                y: 0.5,
                orientation: None,
                edge: None,
            },
            t0 + Duration::from_millis(130),
            agent_epoch,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err_blocked, PhysicalIosError::BlockedBundle);
    assert_eq!(fg_count(), 4);
}

/// R2-A Test #5a: Cancelling an in-flight TouchBegin or disconnecting WS mid-drag / mid-TouchEnd
/// triggers TouchCancel + release_hid cleanup for that conn_id without touching another
/// connection's active contacts.
#[tokio::test]
async fn input_ws_cancel_in_flight_touch_begin_and_end_releases_hid_and_isolates_connections() {
    let backend = FakePhysicalIosBackend::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let service = Arc::new(PhysicalIosService::new(backend.clone()));
    let guard = HttpGuard::new(HttpGuardConfig::base(Some(port), true));
    let media_tickets = MediaTicketStore::default();
    let state = PhysicalIosProxyState::new(
        service.clone(),
        guard,
        media_tickets,
        OP_TOKEN.into(),
        Some(AGENT_TOKEN.into()),
    )
    .expect("valid proxy credentials");
    let input_tickets = state.input_tickets().clone();
    let app = router(state);
    let server_task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let base = format!("http://127.0.0.1:{port}");
    let http = test_http();
    service.set_control_mode(UDID, true).await.unwrap();

    let mint_input_ticket = || {
        let http = http.clone();
        let base = base.clone();
        async move {
            let res = http
                .post(format!("{base}/api/device/physical-ios/input-ticket"))
                .header("Origin", "goat2://app")
                .bearer_auth(OP_TOKEN)
                .json(&json!({"udid": UDID}))
                .send()
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK);
            res.json::<Value>().await.unwrap()["ticket"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };
    let connect_ws = |ticket: String| async move {
        let mut req = format!(
            "ws://127.0.0.1:{port}/api/device/physical-ios/{UDID}/input?inputTicket={ticket}"
        )
        .into_client_request()
        .unwrap();
        req.headers_mut()
            .insert("Origin", "goat2://app".parse().unwrap());
        tokio_tungstenite::connect_async(req).await.unwrap().0
    };

    // Connection 2 holds active contactId 1 throughout Connection 1's cancellation.
    let ticket2 = mint_input_ticket().await;
    let mut ws2 = connect_ws(ticket2).await;
    ws2.send(TungMsg::Text(
        json!({"type": "touchBegin", "contactId": 1, "x": 0.2, "y": 0.2})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let ack2 = tokio::time::timeout(Duration::from_secs(2), ws2.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let TungMsg::Text(txt2) = ack2 else {
        panic!("expected text ack for ws2");
    };
    assert_eq!(serde_json::from_str::<Value>(&txt2).unwrap()["ok"], true);

    // Case 1: Connection 1 sends TouchBegin(contactId 0) and is cancelled mid-await by ticket revoke.
    let ticket1 = mint_input_ticket().await;
    let mut ws1 = connect_ws(ticket1.clone()).await;

    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let hid_released = Arc::new(tokio::sync::Notify::new());
    {
        let mut s = backend.state.lock().unwrap();
        s.calls.clear();
        s.live_touch_hold_phase = Some("touchBegin");
        s.live_touch_entered = Some(entered.clone());
        s.live_touch_release = Some(release.clone());
        s.release_hid_notify = Some(hid_released.clone());
    }

    ws1.send(TungMsg::Text(
        json!({"type": "touchBegin", "contactId": 0, "x": 0.5, "y": 0.5})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .expect("TouchBegin entered backend.send_live_touch");

    // Revoke ws1's input ticket while TouchBegin is blocked in backend.send_live_touch!
    let hid_wait = hid_released.notified();
    assert!(input_tickets.revoke(&ticket1));
    tokio::time::timeout(Duration::from_secs(2), hid_wait)
        .await
        .expect("cancelled in-flight TouchBegin must trigger TouchCancel + release_hid");

    {
        let calls = backend.calls();
        assert!(
            calls.iter().any(|c| matches!(
                c,
                BackendCall::SendLiveTouch {
                    event: PhysicalLiveTouchEvent::TouchCancel { contact_id: 0 },
                    ..
                }
            )),
            "cancelled in-flight TouchBegin must emit TouchCancel(0), calls={calls:?}"
        );
        assert!(
            !calls.iter().any(|c| matches!(
                c,
                BackendCall::SendLiveTouch {
                    event: PhysicalLiveTouchEvent::TouchCancel { contact_id: 1 },
                    ..
                }
            )),
            "ws1 cleanup must NOT cancel ws2's contactId 1, calls={calls:?}"
        );
        assert!(
            calls
                .iter()
                .any(|c| matches!(c, BackendCall::ReleaseHid(u) if u == UDID)),
            "cancelled in-flight TouchBegin must call release_hid"
        );
    }

    // Clear hold hooks and prove ws2's contactId 1 is STILL active and can TouchMove + TouchEnd!
    {
        let mut s = backend.state.lock().unwrap();
        s.live_touch_hold_phase = None;
        s.live_touch_entered = None;
        s.live_touch_release = None;
        s.release_hid_notify = None;
    }
    for frame in [
        json!({"type": "touchMove", "contactId": 1, "x": 0.25, "y": 0.25}),
        json!({"type": "touchEnd", "contactId": 1, "x": 0.3, "y": 0.3}),
    ] {
        ws2.send(TungMsg::Text(frame.to_string().into()))
            .await
            .unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(2), ws2.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let TungMsg::Text(txt) = reply else {
            panic!("expected text reply for ws2");
        };
        assert_eq!(
            serde_json::from_str::<Value>(&txt).unwrap()["ok"],
            true,
            "ws2 contact 1 must remain active after ws1 cleanup"
        );
    }

    // Case 2: Cancel an in-flight TouchEnd mid-await -> must emit TouchCancel + release_hid.
    let ticket3 = mint_input_ticket().await;
    let mut ws3 = connect_ws(ticket3.clone()).await;
    ws3.send(TungMsg::Text(
        json!({"type": "touchBegin", "contactId": 2, "x": 0.4, "y": 0.4})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(2), ws3.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();

    let end_entered = Arc::new(tokio::sync::Notify::new());
    let end_release = Arc::new(tokio::sync::Notify::new());
    let end_hid_released = Arc::new(tokio::sync::Notify::new());
    {
        let mut s = backend.state.lock().unwrap();
        s.calls.clear();
        s.live_touch_hold_phase = Some("touchEnd");
        s.live_touch_entered = Some(end_entered.clone());
        s.live_touch_release = Some(end_release.clone());
        s.release_hid_notify = Some(end_hid_released.clone());
    }
    ws3.send(TungMsg::Text(
        json!({"type": "touchEnd", "contactId": 2, "x": 0.4, "y": 0.4})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(2), end_entered.notified())
        .await
        .expect("TouchEnd entered backend.send_live_touch");
    let end_hid_wait = end_hid_released.notified();
    assert!(input_tickets.revoke(&ticket3));
    tokio::time::timeout(Duration::from_secs(2), end_hid_wait)
        .await
        .expect("cancelled in-flight TouchEnd must trigger TouchCancel + release_hid");
    let end_calls = backend.calls();
    assert!(
        end_calls.iter().any(|c| matches!(
            c,
            BackendCall::SendLiveTouch {
                event: PhysicalLiveTouchEvent::TouchCancel { contact_id: 2 },
                ..
            }
        )),
        "cancelled in-flight TouchEnd must emit TouchCancel(2), calls={end_calls:?}"
    );
    assert!(
        end_calls
            .iter()
            .any(|c| matches!(c, BackendCall::ReleaseHid(u) if u == UDID)),
        "cancelled in-flight TouchEnd must call release_hid"
    );

    // Case 3: Abrupt WS disconnect mid-drag -> must emit TouchCancel + release_hid.
    let drop_hid_released = Arc::new(tokio::sync::Notify::new());
    {
        let mut s = backend.state.lock().unwrap();
        s.calls.clear();
        s.live_touch_hold_phase = None;
        s.live_touch_entered = None;
        s.live_touch_release = None;
        s.release_hid_notify = Some(drop_hid_released.clone());
    }
    let ticket4 = mint_input_ticket().await;
    let mut ws4 = connect_ws(ticket4).await;
    ws4.send(TungMsg::Text(
        json!({"type": "touchBegin", "contactId": 3, "x": 0.6, "y": 0.6})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(2), ws4.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let drop_hid_wait = drop_hid_released.notified();
    drop(ws4);
    tokio::time::timeout(Duration::from_secs(2), drop_hid_wait)
        .await
        .expect("abrupt WS disconnect mid-drag must trigger TouchCancel + release_hid");
    let drop_calls = backend.calls();
    assert!(
        drop_calls.iter().any(|c| matches!(
            c,
            BackendCall::SendLiveTouch {
                event: PhysicalLiveTouchEvent::TouchCancel { contact_id: 3 },
                ..
            }
        )),
        "abrupt WS disconnect mid-drag must emit TouchCancel(3), calls={drop_calls:?}"
    );

    drop(ws1);
    drop(ws2);
    drop(ws3);
    server_task.abort();
}

/// Plan 2026-12-09 S12 (with the CU audit's five cases): the USB default grants agent control on
/// discovery only; one UDID on USB and Wi-Fi counts as USB; leaving USB ends the automatic control and its
/// leases at once; a poll that misses a device never undoes a person's Disable or pause.
#[tokio::test]
async fn usb_control_default_follows_discovery_and_never_undoes_a_person() {
    const USB_UDID: &str = "00008140-001A2B3C4D5E6F7A";
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend.clone());
    service.set_usb_control_default(Arc::new(|_: &str| true));

    // 1. Before the first discovery pass nothing is granted: control stays refused.
    assert!(!service.device_policy(USB_UDID).allow_control);
    assert!(matches!(
        service.ensure(USB_UDID, true),
        Err(PhysicalIosError::ControlDisabled)
    ));

    // 2. The same UDID reported on Wi-Fi first and USB second is one USB device with control.
    let mut usb = backend.state.lock().unwrap().devices[0].clone();
    let mut wifi = usb.clone();
    wifi.transport = TransportKind::Wifi;
    usb.wifi_host = None;
    backend.state.lock().unwrap().devices = vec![wifi.clone(), usb.clone()];
    let listed = service.list_devices().await.unwrap();
    let mine: Vec<_> = listed.iter().filter(|d| d.udid == USB_UDID).collect();
    assert_eq!(mine.len(), 1, "{listed:?}");
    assert_eq!(mine[0].transport, TransportKind::Usb);
    assert!(mine[0].allow_control);
    assert!(service.ensure(USB_UDID, true).is_ok());
    let epoch = service.control_epoch(USB_UDID);

    // 3. Now on Wi-Fi only: the automatic control ends at once (epoch bumped, sidecar revoked, HID released).
    backend.clear_calls();
    backend.state.lock().unwrap().devices = vec![wifi.clone()];
    let listed = service.list_devices().await.unwrap();
    assert!(
        !listed
            .iter()
            .find(|d| d.udid == USB_UDID)
            .unwrap()
            .allow_control
    );
    assert!(service.control_epoch(USB_UDID) > epoch);
    let calls = backend.calls();
    assert!(
        calls
            .iter()
            .any(|c| matches!(c, BackendCall::RevokeControl { udid, .. } if udid == USB_UDID)),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|c| matches!(c, BackendCall::ReleaseHid(udid) if udid == USB_UDID)),
        "{calls:?}"
    );
    // Back on USB: the automatic control returns; unplugged entirely: it ends again.
    backend.state.lock().unwrap().devices = vec![usb.clone()];
    service.list_devices().await.unwrap();
    assert!(service.device_policy(USB_UDID).allow_control);
    backend.state.lock().unwrap().devices = vec![];
    service.list_devices().await.unwrap();
    assert!(!service.device_policy(USB_UDID).allow_control);

    // 4. A person's Disable and a pause survive polls that miss the device and its return on USB.
    backend.state.lock().unwrap().devices = vec![usb.clone()];
    service.list_devices().await.unwrap();
    service.set_control_mode(USB_UDID, false).await.unwrap();
    service.pause(USB_UDID).await.unwrap();
    backend.state.lock().unwrap().devices = vec![];
    service.list_devices().await.unwrap();
    backend.state.lock().unwrap().devices = vec![usb.clone()];
    let listed = service.list_devices().await.unwrap();
    let phone = listed.iter().find(|d| d.udid == USB_UDID).unwrap();
    assert!(
        !phone.allow_control,
        "a person's Disable is never undone by the USB default"
    );
    assert!(
        phone.paused,
        "a pause survives a poll that missed the device"
    );
    // A person's Enable is theirs too: leaving USB does not end it.
    service.resume(USB_UDID).await.unwrap();
    service.set_control_mode(USB_UDID, true).await.unwrap();
    backend.state.lock().unwrap().devices = vec![wifi];
    service.list_devices().await.unwrap();
    assert!(service.device_policy(USB_UDID).allow_control);
}

/// Without the device service's default (a standalone proxy, older wiring) devices still start read-only.
#[tokio::test]
async fn without_a_usb_default_devices_start_read_only() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend);
    let listed = service.list_devices().await.unwrap();
    assert!(listed.iter().all(|d| !d.allow_control), "{listed:?}");
}

/// Owner mandate 2026-12-16: the person can finish any authentication on their own phone (lock
/// screen, passcode, OTP, banking or authenticator apps, an incoming verification call) from the
/// Device tab, while an agent in the same state stays refused.
#[tokio::test]
async fn operator_input_passes_lock_incoming_call_and_sensitive_apps_while_agents_stay_refused() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend.clone());
    service.set_control_mode(UDID, true).await.unwrap();
    service.set_block_sensitive_apps(true);

    let states = [
        (
            "locked passcode screen",
            ForegroundState {
                bundle_id: Some("com.apple.springboard".into()),
                locked: true,
                incoming_call_detected: false,
                top_banner_detected: false,
                observed_bundle_ids: vec![],
            },
            PhysicalIosError::DeviceLocked,
        ),
        (
            "incoming verification call",
            ForegroundState {
                bundle_id: Some("com.apple.InCallService".into()),
                locked: false,
                incoming_call_detected: true,
                top_banner_detected: false,
                observed_bundle_ids: vec![],
            },
            PhysicalIosError::IncomingCallActive,
        ),
        (
            "banking app OTP prompt",
            ForegroundState {
                bundle_id: Some("com.vivarepublica.cash".into()),
                locked: false,
                incoming_call_detected: false,
                top_banner_detected: false,
                observed_bundle_ids: vec![],
            },
            PhysicalIosError::BlockedBundle,
        ),
    ];
    for (label, fg, agent_refusal) in states {
        backend.set_foreground(fg);
        assert_eq!(
            service
                .send_input(UDID, "agent", PhysicalInputCommand::Tap { x: 0.5, y: 0.5 })
                .await
                .unwrap_err(),
            agent_refusal,
            "agent must stay refused on {label}"
        );
        backend.clear_calls();
        for command in [
            PhysicalInputCommand::Tap { x: 0.5, y: 0.6 },
            PhysicalInputCommand::TypeText {
                text: "123456".into(),
                strategy: None,
            },
        ] {
            service
                .send_operator_input(UDID, command)
                .await
                .unwrap_or_else(|e| panic!("operator input refused on {label}: {e:?}"));
        }
        assert_eq!(
            backend
                .calls()
                .iter()
                .filter(|c| matches!(c, BackendCall::SendInput { .. }))
                .count(),
            2,
            "both operator inputs reach the device on {label}"
        );
    }

    // The person may open a banking or authenticator app; an agent may not while blocking is on.
    backend.set_foreground(ForegroundState {
        bundle_id: Some("com.apple.springboard".into()),
        locked: false,
        incoming_call_detected: false,
        top_banner_detected: false,
        observed_bundle_ids: vec![],
    });
    assert_eq!(
        service
            .launch_app(UDID, "agent", "com.kakaobank.channel")
            .await
            .unwrap_err(),
        PhysicalIosError::BlockedBundle
    );
    backend.clear_calls();
    service
        .send_operator_input(
            UDID,
            PhysicalInputCommand::LaunchApp {
                bundle_id: "com.kakaobank.channel".into(),
            },
        )
        .await
        .expect("operator may open a banking app");
    assert!(backend.calls().contains(&BackendCall::LaunchApp {
        udid: UDID.into(),
        bundle_id: "com.kakaobank.channel".into(),
    }));
}

/// #6351: the public detail of an upstream failure is the device side's error code and a fixed
/// sentence for a diagnostic it recognizes; no text from the device is ever repeated, so paths,
/// names, addresses and credentials cannot leak, and a huge message is read only up to a bound.
#[test]
fn upstream_detail_is_a_code_and_fixed_diagnostics_only() {
    let detail = |raw: &str| PhysicalIosError::UpstreamError(raw.to_owned()).public_detail();
    assert_eq!(
        detail("transport_error: iOS wire transport error: device socket io failed").as_deref(),
        Some("transport_error: The connection to the device failed.")
    );
    let developer = detail(
        "mount_failed: Developer mode is not enabled on device (kAMDMobileImageMounterDiskImageRestricted, CoreDeviceError 12040)",
    )
    .unwrap();
    assert!(
        developer.starts_with("mount_failed: Developer Mode is off"),
        "{developer}"
    );
    assert!(developer.contains("Settings > Privacy & Security > Developer Mode"));
    assert_eq!(detail("tunnel_error").as_deref(), Some("tunnel_error"));
    // A message without a code still names a diagnostic it mentions.
    assert_eq!(
        detail("UDS sidecar request timed out").as_deref(),
        Some("The device did not answer in time.")
    );
    // A specific diagnostic wins over the generic transport code it arrives with.
    assert_eq!(
        detail("transport_error: tunnel could not start").as_deref(),
        Some("transport_error: The secure tunnel to the device could not be opened.")
    );
    // Only known codes are shown: a leading device identifier or unknown word is not.
    assert_eq!(detail("deadbeefcafe0123456789abcdef0000: not found"), None);
    assert_eq!(detail("weird_vendor_code: something"), None);
    assert_eq!(
        detail("screenshot unavailable"),
        None,
        "no code, no known diagnostic"
    );
    assert_eq!(detail("   "), None);
    // Nothing the device wrote comes through, whatever its shape.
    for raw in [
        "auth_failed: Authorization: Bearer abc123",
        "auth_failed: Authorization:Bearer abc123",
        "auth_failed: password= abc123",
        "auth_failed: password:shortvalue \"two words\"",
        "open_failed: /Users/John Smith/Library/x.plist at host=10.0.0.1 for 00008140-001A2B3C4D5E6F7A",
        "/var/run/usbmuxd: refused by bob@example.com",
        "Bearer: abc123",
    ] {
        let out = detail(raw).unwrap_or_default();
        for leaked in [
            "abc123",
            "shortvalue",
            "two words",
            "John",
            "Smith",
            "10.0.0.1",
            "00008140",
            "/var",
            "bob",
        ] {
            assert!(!out.contains(leaked), "{leaked} leaked from {raw:?}: {out}");
        }
    }
    // A path is neither a code nor evidence: only the message's own words decide.
    assert_eq!(detail("/var/run/usbmuxd: refused"), None);
    assert_eq!(
        detail("usbmuxd: connect failed").as_deref(),
        Some("usbmuxd is not reachable on this computer.")
    );
    assert_eq!(
        detail("transport_error: io failed on /var/run/usbmuxd").as_deref(),
        Some("transport_error"),
        "the socket path does not make it a usbmuxd problem"
    );
    // Bounded: only the first 4 KiB is read, and a diagnostic past it is not seen.
    let huge = format!("io_error: {}developer mode", "x:".repeat(4 * 1024 * 1024));
    assert_eq!(detail(&huge).as_deref(), Some("io_error"));
    assert_eq!(PhysicalIosError::ControlDisabled.public_detail(), None);
    assert_eq!(
        PhysicalIosError::SidecarUnavailable("/private/var/x".into()).public_detail(),
        None
    );
}

#[path = "device_presence_tests.rs"]
mod device_presence_tests;
