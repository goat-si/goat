use std::sync::{
    Arc, Mutex as StdMutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

use async_trait::async_trait;
use axum::http::StatusCode;
use futures_util::{SinkExt, StreamExt};
use goat2_phone::{
    ActionEffect, BoundingBox, DeviceCapabilities, DeviceDescriptor, DigitizerEdge, DriverCommand,
    ElementRef, LiveInputEvent, LockStateReport, Observation, ObservedElement,
    Orientation as PhoneOrientation, PhoneDriver, PhoneError, Platform, SnapshotId,
};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message as TungMsg;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::device::proxy::MediaTicketStore;
use crate::http_guard::{HttpGuard, HttpGuardConfig};

use super::*;

pub(super) const NATIVE_UDID: &str = "00008140-001A2B3C4D5E6F7A";
pub(super) const NATIVE_OP_TOKEN: &str = "native-operator-bearer-token-32b";
const NATIVE_AGENT_TOKEN: &str = "native-agent-bearer-token-dist00";

/// One button on a test screen: its label, its value, and its place (x, y in points).
type ScreenElement = (&'static str, Option<&'static str>, f64, f64);

struct ContractPhoneDriver {
    descriptor: DeviceDescriptor,
    locked: AtomicBool,
    lock_unknown: AtomicBool,
    secure_field_value: StdMutex<Option<String>>,
    extra_button: StdMutex<Option<String>>,
    extra_first: AtomicBool,
    screen: StdMutex<Option<Vec<ScreenElement>>>,
    secure_screen_detected: AtomicBool,
    foreground_bundle: StdMutex<String>,
    observe_count: AtomicUsize,
    live_events: StdMutex<Vec<LiveInputEvent>>,
    commands: StdMutex<Vec<DriverCommand>>,
    release_hid_count: AtomicUsize,
    stop_streams_count: AtomicUsize,
    snap_seq: AtomicUsize,
}

impl ContractPhoneDriver {
    fn new(udid: &str) -> Arc<Self> {
        Arc::new(Self {
            descriptor: DeviceDescriptor {
                device_id: udid.to_owned(),
                host_id: "local".to_owned(),
                platform: Platform::PhysicalIos,
                name: "Contract iPhone 17".to_owned(),
                os_version: "27.2.1".to_owned(),
                transport: "usb".to_owned(),
                locked: Some(false),
                orientation: PhoneOrientation::Portrait,
                scale_factor: 3.0,
            },
            locked: AtomicBool::new(false),
            lock_unknown: AtomicBool::new(false),
            secure_field_value: StdMutex::new(None),
            extra_button: StdMutex::new(None),
            extra_first: AtomicBool::new(false),
            screen: StdMutex::new(None),
            secure_screen_detected: AtomicBool::new(false),
            foreground_bundle: StdMutex::new("com.apple.mobilesafari".to_owned()),
            observe_count: AtomicUsize::new(0),
            live_events: StdMutex::new(Vec::new()),
            commands: StdMutex::new(Vec::new()),
            release_hid_count: AtomicUsize::new(0),
            stop_streams_count: AtomicUsize::new(0),
            snap_seq: AtomicUsize::new(0),
        })
    }

    fn observe_count(&self) -> usize {
        self.observe_count.load(Ordering::SeqCst)
    }

    fn reset_observe_count(&self) {
        self.observe_count.store(0, Ordering::SeqCst);
    }

    fn live_events(&self) -> Vec<LiveInputEvent> {
        self.live_events.lock().unwrap().clone()
    }

    fn clear_live_events(&self) {
        self.live_events.lock().unwrap().clear();
    }

    fn commands(&self) -> Vec<DriverCommand> {
        self.commands.lock().unwrap().clone()
    }

    fn clear_commands(&self) {
        self.commands.lock().unwrap().clear();
    }

    fn set_locked(&self, locked: bool) {
        self.locked.store(locked, Ordering::SeqCst);
    }

    /// Observations report `locked: None` (the driver cannot tell).
    fn set_lock_unknown(&self, unknown: bool) {
        self.lock_unknown.store(unknown, Ordering::SeqCst);
    }

    /// Adds a secure password field carrying `value` to every observation.
    fn set_secure_field_value(&self, value: Option<&str>) {
        *self.secure_field_value.lock().unwrap() = value.map(str::to_owned);
    }

    /// Adds a plain button labelled `label` (@e2) to every observation.
    fn set_extra_button(&self, label: Option<&str>) {
        *self.extra_button.lock().unwrap() = label.map(str::to_owned);
    }

    /// Lists the extra button before "Continue", so the refs (@e1, @e2) name the other element.
    fn set_extra_first(&self, first: bool) {
        self.extra_first.store(first, Ordering::SeqCst);
    }

    /// Replaces the observed elements with `screen`, in order (@e1, @e2, ...).
    fn set_screen(&self, screen: &[ScreenElement]) {
        *self.screen.lock().unwrap() = Some(screen.to_vec());
    }

    fn set_secure_screen_detected(&self, secure: bool) {
        self.secure_screen_detected.store(secure, Ordering::SeqCst);
    }

    fn set_foreground_bundle(&self, bundle: &str) {
        *self.foreground_bundle.lock().unwrap() = bundle.to_owned();
    }
}

#[async_trait]
impl PhoneDriver for ContractPhoneDriver {
    fn platform(&self) -> Platform {
        Platform::PhysicalIos
    }

    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities {
            platform: Platform::PhysicalIos,
            supports_ax_tree: true,
            supports_hevc_stream: true,
            supports_hid_input: true,
            supports_lock_state: true,
            supports_zero_touch_secret: true,
            implemented: true,
        }
    }

    async fn list_devices(&self) -> Result<Vec<DeviceDescriptor>, PhoneError> {
        Ok(vec![self.descriptor.clone()])
    }

    async fn lock_state(&self, device_id: &str) -> Result<LockStateReport, PhoneError> {
        if device_id != self.descriptor.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        Ok(if self.locked.load(Ordering::SeqCst) {
            LockStateReport::Locked
        } else {
            LockStateReport::Unlocked
        })
    }

    async fn observe(&self, device_id: &str) -> Result<Observation, PhoneError> {
        if device_id != self.descriptor.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        self.observe_count.fetch_add(1, Ordering::SeqCst);
        let seq = self.snap_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let snapshot_id = SnapshotId::new(format!("snap_contract_{seq}")).unwrap();
        let locked = self.locked.load(Ordering::SeqCst);
        let fg = self.foreground_bundle.lock().unwrap().clone();
        let lock_unknown = self.lock_unknown.load(Ordering::SeqCst);
        let secure_value = self.secure_field_value.lock().unwrap().clone();
        let extra_button = self.extra_button.lock().unwrap().clone();
        let mut obs = Observation {
            device_id: device_id.to_owned(),
            snapshot_id: snapshot_id.clone(),
            platform: Platform::PhysicalIos,
            orientation: PhoneOrientation::Portrait,
            foreground_bundle: Some(fg),
            locked: (!lock_unknown).then_some(locked),
            secure_screen_detected: self.secure_screen_detected.load(Ordering::SeqCst),
            has_password_field: false,
            masked_regions: Vec::new(),
            elements: vec![ObservedElement {
                element_ref: ElementRef::new(snapshot_id.clone(), "@e1").unwrap(),
                role: "button".to_owned(),
                label: "Continue".to_owned(),
                value: None,
                bounds: BoundingBox {
                    x: 40.0,
                    y: 400.0,
                    width: 200.0,
                    height: 48.0,
                },
                enabled: true,
                is_secure: false,
            }],
        };
        if let Some(label) = extra_button {
            obs.elements.push(ObservedElement {
                element_ref: ElementRef::new(snapshot_id.clone(), "@e2").unwrap(),
                role: "button".to_owned(),
                label,
                value: None,
                bounds: BoundingBox {
                    x: 40.0,
                    y: 600.0,
                    width: 200.0,
                    height: 48.0,
                },
                enabled: true,
                is_secure: false,
            });
            if self.extra_first.load(Ordering::SeqCst) {
                obs.elements.swap(0, 1);
                for (position, element) in obs.elements.iter_mut().enumerate() {
                    element.element_ref =
                        ElementRef::new(snapshot_id.clone(), format!("@e{}", position + 1))
                            .unwrap();
                }
            }
        }
        if let Some(screen) = self.screen.lock().unwrap().clone() {
            obs.elements = screen
                .iter()
                .enumerate()
                .map(|(position, (label, value, x, y))| ObservedElement {
                    element_ref: ElementRef::new(
                        snapshot_id.clone(),
                        format!("@e{}", position + 1),
                    )
                    .unwrap(),
                    role: "button".to_owned(),
                    label: (*label).to_owned(),
                    value: value.map(str::to_owned),
                    bounds: BoundingBox {
                        x: *x,
                        y: *y,
                        width: 120.0,
                        height: 44.0,
                    },
                    enabled: true,
                    is_secure: false,
                })
                .collect();
        }
        if let Some(value) = secure_value {
            obs.elements.push(ObservedElement {
                element_ref: ElementRef::new(snapshot_id, "@e2").unwrap(),
                role: "secure_text_field".to_owned(),
                label: "Password".to_owned(),
                value: Some(value),
                bounds: BoundingBox {
                    x: 40.0,
                    y: 500.0,
                    width: 200.0,
                    height: 48.0,
                },
                enabled: true,
                is_secure: true,
            });
        }
        Ok(obs)
    }

    async fn send_command(
        &self,
        device_id: &str,
        command: DriverCommand,
        _control_epoch: u64,
    ) -> Result<ActionEffect, PhoneError> {
        if device_id != self.descriptor.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        self.commands.lock().unwrap().push(command);
        Ok(ActionEffect::Done)
    }

    async fn release_hid(&self, device_id: &str) -> Result<(), PhoneError> {
        if device_id != self.descriptor.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        self.release_hid_count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn send_live_input(
        &self,
        device_id: &str,
        event: LiveInputEvent,
        _control_epoch: u64,
    ) -> Result<ActionEffect, PhoneError> {
        if device_id != self.descriptor.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        self.live_events.lock().unwrap().push(event);
        Ok(ActionEffect::Done)
    }

    async fn stop_streams(&self, device_id: &str) -> Result<(), PhoneError> {
        if device_id != self.descriptor.device_id {
            return Err(PhoneError::DeviceNotFound(device_id.to_owned()));
        }
        self.stop_streams_count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

pub(super) async fn spawn_native_app(
    backend: Arc<NativeRustIosBackend>,
) -> (
    String,
    u16,
    Arc<PhysicalIosService>,
    MediaTicketStore,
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
        NATIVE_OP_TOKEN.into(),
        Some(NATIVE_AGENT_TOKEN.into()),
    )
    .expect("valid proxy credentials");
    let input_tickets = state.input_tickets().clone();
    let app = router(state);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (
        format!("http://127.0.0.1:{port}"),
        port,
        service,
        tickets,
        input_tickets,
        handle,
    )
}

/// Rust is the default on supported Unix hosts; the Python sidecar only on explicit request
/// (or where the daemon cannot run).
#[test]
fn native_rust_ios_is_the_default_with_explicit_python_fallbacks() {
    // Default: Rust on a supported Unix host, Python elsewhere.
    assert!(native_rust_ios_selected(None, None, true));
    assert!(native_rust_ios_selected(Some(""), Some(""), true));
    assert!(!native_rust_ios_selected(None, None, false));
    // Explicit opt-outs.
    assert!(!native_rust_ios_selected(Some("0"), None, true));
    assert!(!native_rust_ios_selected(None, Some("1"), true));
    assert!(!native_rust_ios_selected(Some("1"), Some("1"), true));
    // Explicit opt-in on a host without the default.
    assert!(native_rust_ios_selected(Some("1"), None, false));
    // Unrecognized values keep the platform default.
    assert!(native_rust_ios_selected(Some("true"), Some("0"), true));
    assert!(!native_rust_ios_selected(Some("true"), None, false));
}

#[tokio::test]
async fn native_backend_router_live_touch_60hz_curtain_epoch_and_edge_buttons() {
    let driver = ContractPhoneDriver::new(NATIVE_UDID);
    let backend = Arc::new(
        NativeRustIosBackend::with_driver(driver.descriptor.clone(), driver.clone()).await,
    );
    let (base, port, service, media_tickets, _input_tickets, server_task) =
        spawn_native_app(backend.clone()).await;
    let http = reqwest::Client::builder().no_proxy().build().unwrap();

    // 1. Device discovery works over NativeRustIosBackend.
    let devs = service.list_devices().await.unwrap();
    assert_eq!(devs.len(), 1);
    assert_eq!(devs[0].udid, NATIVE_UDID);

    // 2. Enable control mode as operator.
    let res = http
        .post(format!(
            "{base}/api/device/physical-ios/{NATIVE_UDID}/control-mode"
        ))
        .header("Origin", "goat2://app")
        .bearer_auth(NATIVE_OP_TOKEN)
        .json(&json!({"allowControl": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // 3. Mint operator-only inputTicket and verify wsTicket (MediaTicket) is STILL 403 on /input.
    let media_ticket = media_tickets.mint(Some("goat2://app".into())).unwrap();
    let mut denied_ws_req = format!(
        "ws://127.0.0.1:{port}/api/device/physical-ios/{NATIVE_UDID}/input?wsTicket={}",
        media_ticket.ticket
    )
    .into_client_request()
    .unwrap();
    denied_ws_req
        .headers_mut()
        .insert("Origin", "goat2://app".parse().unwrap());
    let ws_err = tokio_tungstenite::connect_async(denied_ws_req)
        .await
        .unwrap_err();
    assert!(ws_err.to_string().contains("403"));

    let ticket_res = http
        .post(format!("{base}/api/device/physical-ios/input-ticket"))
        .header("Origin", "goat2://app")
        .bearer_auth(NATIVE_OP_TOKEN)
        .json(&json!({"udid": NATIVE_UDID}))
        .send()
        .await
        .unwrap();
    assert_eq!(ticket_res.status(), StatusCode::OK);
    let ticket_json: Value = ticket_res.json().await.unwrap();
    assert_eq!(ticket_json["ok"], true);
    let input_ticket = ticket_json["ticket"].as_str().unwrap().to_owned();

    // 4. Connect /input WS with inputTicket + Origin and stream touchBegin -> 5x touchMove -> touchEnd.
    let mut ws_req = format!(
        "ws://127.0.0.1:{port}/api/device/physical-ios/{NATIVE_UDID}/input?inputTicket={input_ticket}"
    )
    .into_client_request()
    .unwrap();
    ws_req
        .headers_mut()
        .insert("Origin", "goat2://app".parse().unwrap());
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_req)
        .await
        .expect("inputTicket authorizes /input WS");

    driver.reset_observe_count();
    driver.clear_live_events();

    async fn send_and_read(
        ws: &mut tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        payload: Value,
    ) -> Value {
        ws.send(TungMsg::Text(payload.to_string().into()))
            .await
            .unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .expect("WS reply timeout")
            .expect("WS stream open")
            .expect("WS frame ok");
        let TungMsg::Text(txt) = reply else {
            panic!("expected text WS reply, got {reply:?}");
        };
        serde_json::from_str::<Value>(&txt).unwrap()
    }

    let begin_ack = send_and_read(
        &mut ws,
        json!({"type": "touchBegin", "contactId": 0, "x": 0.5, "y": 0.98, "edge": "bottom"}),
    )
    .await;
    assert_eq!(begin_ack, json!({"ok": true, "phase": "touchBegin"}));
    assert_eq!(
        driver.observe_count(),
        1,
        "touchBegin checks foreground_state once"
    );

    for step in 1..=5 {
        let y = 0.98 - (step as f64) * 0.1;
        let move_ack = send_and_read(
            &mut ws,
            json!({"type": "touchMove", "contactId": 0, "x": 0.5, "y": y}),
        )
        .await;
        assert_eq!(move_ack, json!({"ok": true, "phase": "touchMove"}));
    }
    let end_ack = send_and_read(
        &mut ws,
        json!({"type": "touchEnd", "contactId": 0, "x": 0.5, "y": 0.45}),
    )
    .await;
    assert_eq!(end_ack, json!({"ok": true, "phase": "touchEnd"}));

    assert_eq!(
        driver.observe_count(),
        1,
        "touchMove (x5) and touchEnd MUST NOT trigger foreground_state/AX scans"
    );
    let events = driver.live_events();
    assert_eq!(events.len(), 7, "1 begin + 5 moves + 1 end");
    assert!(matches!(
        events[0],
        LiveInputEvent::TouchBegin {
            contact_id: 0,
            edge: DigitizerEdge::Bottom,
            ..
        }
    ));
    assert!(matches!(
        events[6],
        LiveInputEvent::TouchEnd { contact_id: 0, .. }
    ));

    // 5. PrivacyCurtainGate blocks live touch fail-closed; releasing hold restores control.
    driver.clear_live_events();
    {
        let _curtain_hold = backend
            .adapter()
            .privacy_curtain()
            .acquire_device_hold(NATIVE_UDID);
        let curtained = send_and_read(
            &mut ws,
            json!({"type": "touchBegin", "contactId": 1, "x": 0.4, "y": 0.4}),
        )
        .await;
        assert_eq!(curtained["ok"], false);
        assert_eq!(curtained["code"], "control_disabled");
        assert!(
            driver.live_events().is_empty(),
            "curtain must prevent any event reaching driver"
        );
    }
    let after_curtain = send_and_read(
        &mut ws,
        json!({"type": "touchBegin", "contactId": 1, "x": 0.4, "y": 0.4}),
    )
    .await;
    assert_eq!(after_curtain["ok"], true);
    let cancel_ack = send_and_read(&mut ws, json!({"type": "touchCancel", "contactId": 1})).await;
    assert_eq!(cancel_ack, json!({"ok": true, "phase": "touchCancel"}));

    // 6. Edge gesture buttons (app-switcher, control-center, notification-center) and hardware buttons.
    driver.clear_commands();
    for btn in [
        "app-switcher",
        "control-center",
        "notification-center",
        "home",
        "lock",
        "volume-up",
        "volume-down",
    ] {
        let ack = send_and_read(&mut ws, json!({"type": "button", "name": btn})).await;
        assert_eq!(ack["ok"], true, "button {btn} should succeed: {ack}");
    }
    let cmds = driver.commands();
    assert_eq!(cmds.len(), 7);
    assert!(matches!(cmds[0], DriverCommand::Swipe { .. }));
    assert!(matches!(cmds[1], DriverCommand::Swipe { .. }));
    assert!(matches!(cmds[2], DriverCommand::Swipe { .. }));
    assert_eq!(
        cmds[3],
        DriverCommand::PressButton {
            button: "home".to_owned()
        }
    );
    assert_eq!(
        cmds[4],
        DriverCommand::PressButton {
            button: "lock".to_owned()
        }
    );
    assert_eq!(
        cmds[5],
        DriverCommand::PressButton {
            button: "volume_up".to_owned()
        }
    );
    assert_eq!(
        cmds[6],
        DriverCommand::PressButton {
            button: "volume_down".to_owned()
        }
    );

    // 7. Pausing closes the live WS immediately and rejects further live touches with device_paused.
    service.pause(NATIVE_UDID).await.unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(2), ws.next()).await;
    assert!(
        matches!(
            closed,
            Ok(None) | Ok(Some(Ok(TungMsg::Close(_)))) | Ok(Some(Err(_)))
        ),
        "pause must close active /input WS immediately, got {closed:?}"
    );
    let paused_err = service
        .send_live_touch(
            NATIVE_UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchBegin {
                contact_id: 0,
                x: 0.5,
                y: 0.5,
                orientation: None,
                edge: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(paused_err, PhysicalIosError::DevicePaused);

    // 8. Resume + control_disabled fail-closed.
    service.resume(NATIVE_UDID).await.unwrap();
    service.set_control_mode(NATIVE_UDID, false).await.unwrap();
    let disabled_err = service
        .send_live_touch(
            NATIVE_UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchBegin {
                contact_id: 0,
                x: 0.5,
                y: 0.5,
                orientation: None,
                edge: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(disabled_err, PhysicalIosError::ControlDisabled);

    // 9. Locked device fails closed on touchBegin and refuses subsequent touchMove cleanly.
    service.set_control_mode(NATIVE_UDID, true).await.unwrap();
    driver.set_locked(true);
    driver.clear_live_events();
    let locked_err = service
        .send_live_touch(
            NATIVE_UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchBegin {
                contact_id: 0,
                x: 0.5,
                y: 0.5,
                orientation: None,
                edge: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(locked_err, PhysicalIosError::DeviceLocked);
    let move_after_locked = service
        .send_live_touch(
            NATIVE_UDID,
            "operator",
            PhysicalLiveTouchEvent::TouchMove {
                contact_id: 0,
                x: 0.5,
                y: 0.4,
                orientation: None,
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(
        move_after_locked,
        PhysicalIosError::InvalidInput(_)
    ));
    assert!(driver.live_events().is_empty());

    // 10. Stale control_epoch fencing directly on NativeRustIosBackend.
    driver.set_locked(false);
    driver.set_foreground_bundle("com.apple.mobilesafari");
    backend.revoke_control(NATIVE_UDID, 5).await.unwrap();
    let stale_err = backend
        .send_live_touch(
            NATIVE_UDID,
            PhysicalLiveTouchEvent::TouchBegin {
                contact_id: 0,
                x: 0.5,
                y: 0.5,
                orientation: None,
                edge: None,
            },
            4,
            Orientation::Portrait,
        )
        .await
        .unwrap_err();
    assert_eq!(stale_err, PhysicalIosError::DevicePaused);

    server_task.abort();
}

/// R2-A Test #4b: NativeRustIosBackend::observe(include_image: true) MUST return
/// image_png_base64: None when privacy curtain is active, when receipt reports
/// secureScreenDetected == true, or when observe_capture reports secure/locked.
#[tokio::test]
async fn native_backend_observe_suppresses_png_on_privacy_curtain_and_secure_screen() {
    let driver = ContractPhoneDriver::new(NATIVE_UDID);
    let backend = Arc::new(
        NativeRustIosBackend::with_driver(driver.descriptor.clone(), driver.clone()).await,
    );
    let capture_calls = Arc::new(AtomicUsize::new(0));
    let capture_secure = Arc::new(AtomicBool::new(false));
    let capture_locked = Arc::new(AtomicBool::new(false));
    {
        let calls = capture_calls.clone();
        let secure = capture_secure.clone();
        let locked = capture_locked.clone();
        backend.set_test_observe_capture(Some(Arc::new(move |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            native_backend::TestObserveCapture {
                secure_screen_detected: secure.load(Ordering::SeqCst),
                lock_state: if locked.load(Ordering::SeqCst) {
                    LockStateReport::Locked
                } else {
                    LockStateReport::Unlocked
                },
                screenshot_png: Some(vec![0x89, b'P', b'N', b'G']),
            }
        })));
    }
    let opts = ObserveOptions {
        include_image: true,
        ..Default::default()
    };

    // 1. Unlocked, uncurtained, non-secure -> image_png_base64 IS returned.
    let clean = backend.observe(NATIVE_UDID, opts.clone()).await.unwrap();
    assert!(
        clean.image_png_base64.is_some(),
        "unlocked non-secure screen should include PNG when include_image=true"
    );
    assert_eq!(capture_calls.load(Ordering::SeqCst), 1);

    // 2. Privacy curtain active -> image_png_base64 MUST be None (and capture skipped).
    capture_calls.store(0, Ordering::SeqCst);
    {
        let _curtain = backend
            .adapter()
            .privacy_curtain()
            .acquire_device_hold(NATIVE_UDID);
        let curtained = backend.observe(NATIVE_UDID, opts.clone()).await.unwrap();
        assert_eq!(
            curtained.image_png_base64, None,
            "privacy curtain must suppress observe PNG"
        );
        assert_eq!(
            capture_calls.load(Ordering::SeqCst),
            0,
            "curtained observe must not even invoke screenshot capture"
        );
    }

    // 3. Observation reports secure_screen_detected == true -> image_png_base64 MUST be None.
    driver.set_secure_screen_detected(true);
    capture_calls.store(0, Ordering::SeqCst);
    let secure_obs = backend.observe(NATIVE_UDID, opts.clone()).await.unwrap();
    assert_eq!(
        secure_obs.image_png_base64, None,
        "secureScreenDetected=true must suppress observe PNG"
    );
    assert_eq!(
        capture_calls.load(Ordering::SeqCst),
        0,
        "secureScreenDetected=true must not even invoke screenshot capture"
    );
    driver.set_secure_screen_detected(false);

    // 4. Race: observe_capture itself reports secure_screen_detected or LockStateReport::Locked -> None.
    capture_secure.store(true, Ordering::SeqCst);
    let cap_secure = backend.observe(NATIVE_UDID, opts.clone()).await.unwrap();
    assert_eq!(
        cap_secure.image_png_base64, None,
        "capture-level secure_screen_detected must drop screenshot_png"
    );
    capture_secure.store(false, Ordering::SeqCst);

    capture_locked.store(true, Ordering::SeqCst);
    let cap_locked = backend.observe(NATIVE_UDID, opts).await.unwrap();
    assert_eq!(
        cap_locked.image_png_base64, None,
        "capture-level LockStateReport::Locked must drop screenshot_png"
    );
}

/// An observation that cannot tell whether the phone is locked must not release pixels:
/// unknown lock state fails closed for observe images (capture is not even attempted), and a
/// capture that reports an unknown lock state is dropped as well.
#[tokio::test]
async fn native_backend_observe_withholds_png_when_lock_state_is_unknown() {
    let driver = ContractPhoneDriver::new(NATIVE_UDID);
    let backend = Arc::new(
        NativeRustIosBackend::with_driver(driver.descriptor.clone(), driver.clone()).await,
    );
    let capture_calls = Arc::new(AtomicUsize::new(0));
    let capture_unknown = Arc::new(AtomicBool::new(false));
    {
        let calls = capture_calls.clone();
        let unknown = capture_unknown.clone();
        backend.set_test_observe_capture(Some(Arc::new(move |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            native_backend::TestObserveCapture {
                secure_screen_detected: false,
                lock_state: if unknown.load(Ordering::SeqCst) {
                    LockStateReport::Unknown
                } else {
                    LockStateReport::Unlocked
                },
                screenshot_png: Some(vec![0x89, b'P', b'N', b'G']),
            }
        })));
    }
    let opts = ObserveOptions {
        include_image: true,
        ..Default::default()
    };

    driver.set_lock_unknown(true);
    let unknown_obs = backend.observe(NATIVE_UDID, opts.clone()).await.unwrap();
    assert_eq!(
        unknown_obs.image_png_base64, None,
        "observation with unknown lock state must not include a PNG"
    );
    assert_eq!(
        capture_calls.load(Ordering::SeqCst),
        0,
        "unknown lock state must not even invoke screenshot capture"
    );

    driver.set_lock_unknown(false);
    capture_unknown.store(true, Ordering::SeqCst);
    let cap_unknown = backend.observe(NATIVE_UDID, opts.clone()).await.unwrap();
    assert_eq!(
        cap_unknown.image_png_base64, None,
        "capture-level LockStateReport::Unknown must drop screenshot_png"
    );

    capture_unknown.store(false, Ordering::SeqCst);
    let clean = backend.observe(NATIVE_UDID, opts).await.unwrap();
    assert!(clean.image_png_base64.is_some());
}

/// A typed password in a secure field never leaves the native backend: neither through
/// observe elements nor through the raw ax_elements tree.
#[tokio::test]
async fn native_backend_redacts_secure_field_values_in_observe_and_ax_elements() {
    const SECRET: &str = "hunter2-native-typed-secret";
    let driver = ContractPhoneDriver::new(NATIVE_UDID);
    driver.set_secure_field_value(Some(SECRET));
    let backend = Arc::new(
        NativeRustIosBackend::with_driver(driver.descriptor.clone(), driver.clone()).await,
    );

    let obs = backend
        .observe(NATIVE_UDID, ObserveOptions::default())
        .await
        .unwrap();
    let password = obs
        .elements
        .iter()
        .find(|e| e.label == "Password")
        .expect("secure field is still listed so the agent can target it");
    assert_eq!(password.text, None, "secure field value must be redacted");
    assert!(!serde_json::to_string(&obs).unwrap().contains(SECRET));

    let ax = backend.ax_elements(NATIVE_UDID).await.unwrap();
    assert!(
        !ax.to_string().contains(SECRET),
        "raw ax_elements must not carry the secure value"
    );
}

#[test]
fn elements_from_detail_drops_secure_values_even_if_the_driver_sent_one() {
    let detail = json!({
        "elements": [
            {
                "elementRef": { "snapshotId": "snap_map_1", "refId": "@e1" },
                "role": "secure_text_field",
                "label": "Passcode",
                "value": "123456",
                "bounds": { "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0 },
                "enabled": true,
                "isSecure": true
            },
            {
                "elementRef": { "snapshotId": "snap_map_1", "refId": "@e2" },
                "role": "text_field",
                "label": "Name",
                "value": "Alice",
                "bounds": { "x": 0.0, "y": 20.0, "width": 10.0, "height": 10.0 },
                "enabled": true,
                "isSecure": false
            }
        ]
    });
    let elements = super::native_backend_map::elements_from_detail(&detail, 100.0, 100.0);
    assert_eq!(elements.len(), 2);
    assert_eq!(elements[0].text, None);
    assert_eq!(elements[1].text.as_deref(), Some("Alice"));
}

/// The pinned agent-iphone cannot start iOS live video, so the native backend refuses to hand
/// out a stream endpoint instead of returning one that would stay black.
#[tokio::test]
async fn native_backend_stream_endpoint_is_an_honest_unavailable_error() {
    let driver = ContractPhoneDriver::new(NATIVE_UDID);
    let backend =
        NativeRustIosBackend::with_driver(driver.descriptor.clone(), driver.clone()).await;
    for format in ["hvcc", "annexb"] {
        let err = backend
            .stream_ws_endpoint_for_format(NATIVE_UDID, format)
            .await
            .err()
            .expect("native stream endpoint must be refused");
        assert_eq!(err.code(), "sidecar_unavailable", "{format}");
    }
}

/// A curtain that moves while a capture is in flight (raised, or raised and cleared again)
/// must keep the captured pixels out of the observe response.
#[tokio::test]
async fn native_backend_observe_drops_png_when_curtain_moves_during_capture() {
    let driver = ContractPhoneDriver::new(NATIVE_UDID);
    let backend = Arc::new(
        NativeRustIosBackend::with_driver(driver.descriptor.clone(), driver.clone()).await,
    );
    let gate = backend.adapter().privacy_curtain();
    let mode = Arc::new(AtomicUsize::new(0));
    {
        let gate = gate.clone();
        let mode = mode.clone();
        backend.set_test_observe_capture(Some(Arc::new(move |dev_id| {
            match mode.load(Ordering::SeqCst) {
                1 => gate.set_global_curtain(true),
                2 => drop(gate.acquire_device_hold(dev_id)),
                _ => {}
            }
            native_backend::TestObserveCapture {
                secure_screen_detected: false,
                lock_state: LockStateReport::Unlocked,
                screenshot_png: Some(vec![0x89, b'P', b'N', b'G']),
            }
        })));
    }
    let opts = ObserveOptions {
        include_image: true,
        ..Default::default()
    };

    assert!(
        backend
            .observe(NATIVE_UDID, opts.clone())
            .await
            .unwrap()
            .image_png_base64
            .is_some()
    );

    mode.store(1, Ordering::SeqCst);
    let raised = backend.observe(NATIVE_UDID, opts.clone()).await.unwrap();
    assert_eq!(raised.image_png_base64, None, "curtain raised mid-capture");
    gate.set_global_curtain(false);

    mode.store(2, Ordering::SeqCst);
    let aba = backend.observe(NATIVE_UDID, opts.clone()).await.unwrap();
    assert_eq!(
        aba.image_png_base64, None,
        "curtain raised and cleared mid-capture"
    );

    mode.store(0, Ordering::SeqCst);
    assert!(
        backend
            .observe(NATIVE_UDID, opts)
            .await
            .unwrap()
            .image_png_base64
            .is_some()
    );
}

/// Native mode presses an accessibility element by label or index on the screen the caller
/// observed: the service binds the press to that observation's element ref (the label matches
/// trimmed and case-insensitively, the index counts the observed elements), and the press then
/// takes exactly the path of a refId press, observing nothing more.
#[tokio::test]
async fn native_ax_press_by_label_or_index_taps_the_element_the_caller_observed() {
    let driver = ContractPhoneDriver::new(NATIVE_UDID);
    // Observations hold "Continue" (@e1) and "Allow" (@e2).
    driver.set_extra_button(Some("Allow"));
    let backend = Arc::new(
        NativeRustIosBackend::with_driver(driver.descriptor.clone(), driver.clone()).await,
    );
    let service = PhysicalIosService::new(backend);
    service.set_control_mode(NATIVE_UDID, true).await.unwrap();
    let observation = service
        .observe(NATIVE_UDID, ObserveOptions::default())
        .await
        .unwrap();
    driver.clear_commands();
    let press =
        |label: Option<&str>, index: Option<usize>, ref_id: Option<&str>| PhysicalActionRequest {
            command: PhysicalInputCommand::AxPress {
                label: label.map(str::to_owned),
                index,
                ref_id: ref_id.map(str::to_owned),
            },
            expected_observation_id: Some(observation.observation_id.clone()),
            control_lease_id: None,
            call_guard: true,
            banner_guard: false,
            observe_after: false,
            settle_before_observe: false,
            observe_options: None,
            orientation: None,
        };

    let mut observes = Vec::new();
    for request in [
        press(Some("  allow "), None, None),
        press(None, Some(0), None),
        press(None, None, Some("@e1")),
    ] {
        driver.reset_observe_count();
        service
            .execute_action(NATIVE_UDID, "agent", request)
            .await
            .unwrap();
        observes.push(driver.observe_count());
    }
    let taps: Vec<String> = driver
        .commands()
        .into_iter()
        .filter_map(|command| match command {
            DriverCommand::Tap { target } => Some(target.ref_id),
            _ => None,
        })
        .collect();
    assert_eq!(taps, ["@e2", "@e1", "@e1"]);
    assert_eq!(
        observes[0], observes[2],
        "a label press observes no more than a refId press: {observes:?}"
    );
    assert_eq!(observes[1], observes[2], "nor an index press: {observes:?}");

    let missing = service
        .execute_action(NATIVE_UDID, "agent", press(Some("Missing"), None, None))
        .await;
    assert_eq!(missing.err().map(|e| e.code()), Some("not_found"));
    assert_eq!(
        driver
            .commands()
            .iter()
            .filter(|command| matches!(command, DriverCommand::Tap { .. }))
            .count(),
        3,
        "no tap for a label the observation does not hold"
    );
}

/// A press acts only on the screen the caller observed. The service observes again before acting,
/// and when the element at the caller's ref changed or the elements reordered since, the ref no
/// longer names the element the caller chose: native refuses with `stale_screen` and taps nothing.
#[tokio::test]
async fn native_ax_press_refuses_a_ref_whose_element_changed_since_the_caller_observed() {
    let driver = ContractPhoneDriver::new(NATIVE_UDID);
    // The caller observes "Continue" (@e1) and "Allow" (@e2).
    driver.set_extra_button(Some("Allow"));
    let backend = Arc::new(
        NativeRustIosBackend::with_driver(driver.descriptor.clone(), driver.clone()).await,
    );
    let service = PhysicalIosService::new(backend);
    service.set_control_mode(NATIVE_UDID, true).await.unwrap();
    let observation = service
        .observe(NATIVE_UDID, ObserveOptions::default())
        .await
        .unwrap();
    driver.clear_commands();
    let press =
        |label: Option<&str>, index: Option<usize>, ref_id: Option<&str>| PhysicalActionRequest {
            command: PhysicalInputCommand::AxPress {
                label: label.map(str::to_owned),
                index,
                ref_id: ref_id.map(str::to_owned),
            },
            expected_observation_id: Some(observation.observation_id.clone()),
            control_lease_id: None,
            call_guard: true,
            banner_guard: false,
            observe_after: false,
            settle_before_observe: false,
            observe_options: None,
            orientation: None,
        };
    let taps = || -> Vec<String> {
        driver
            .commands()
            .into_iter()
            .filter_map(|command| match command {
                DriverCommand::Tap { target } => Some(target.ref_id),
                _ => None,
            })
            .collect()
    };

    // The element at the caller's ref changed: @e2 now reads "Delete".
    driver.set_extra_button(Some("Delete"));
    let changed = service
        .execute_action(NATIVE_UDID, "agent", press(None, None, Some("@e2")))
        .await;
    assert_eq!(changed.err().map(|e| e.code()), Some("stale_screen"));

    // The elements reordered: @e1 is now "Allow" and @e2 "Continue".
    driver.set_extra_button(Some("Allow"));
    driver.set_extra_first(true);
    for request in [
        press(Some("continue"), None, None),
        press(None, Some(1), None),
        press(None, None, Some("@e1")),
    ] {
        let reordered = service.execute_action(NATIVE_UDID, "agent", request).await;
        assert_eq!(reordered.err().map(|e| e.code()), Some("stale_screen"));
    }
    assert!(taps().is_empty(), "nothing was tapped on a changed screen");

    // The screen matches the caller's observation again: the same press goes through.
    driver.set_extra_first(false);
    service
        .execute_action(NATIVE_UDID, "agent", press(None, None, Some("@e2")))
        .await
        .unwrap();
    assert_eq!(taps(), ["@e2"]);
}

/// The screen check compares what a press selects by: an unlabelled button is chosen by its text,
/// so a new text at the same place is a different element, and two rows that swap keep an
/// identical "Delete" at the same ref and place but put it in another row. Both are refused.
#[tokio::test]
async fn native_ax_press_refuses_a_changed_text_target_and_a_swapped_row() {
    let driver = ContractPhoneDriver::new(NATIVE_UDID);
    let backend = Arc::new(
        NativeRustIosBackend::with_driver(driver.descriptor.clone(), driver.clone()).await,
    );
    let service = PhysicalIosService::new(backend);
    service.set_control_mode(NATIVE_UDID, true).await.unwrap();
    let press =
        |observation_id: &str, label: Option<&str>, index: Option<usize>| PhysicalActionRequest {
            command: PhysicalInputCommand::AxPress {
                label: label.map(str::to_owned),
                index,
                ref_id: None,
            },
            expected_observation_id: Some(observation_id.to_owned()),
            control_lease_id: None,
            call_guard: true,
            banner_guard: false,
            observe_after: false,
            settle_before_observe: false,
            observe_options: None,
            orientation: None,
        };
    let tapped = || {
        driver
            .commands()
            .iter()
            .filter(|command| matches!(command, DriverCommand::Tap { .. }))
            .count()
    };

    // An unlabelled button chosen by its text "Allow" now reads "Delete".
    driver.set_screen(&[("", Some("Allow"), 40.0, 400.0)]);
    let observed = service
        .observe(NATIVE_UDID, ObserveOptions::default())
        .await
        .unwrap();
    driver.set_screen(&[("", Some("Delete"), 40.0, 400.0)]);
    for request in [
        press(&observed.observation_id, Some("allow"), None),
        press(&observed.observation_id, None, Some(0)),
    ] {
        let changed = service.execute_action(NATIVE_UDID, "agent", request).await;
        assert_eq!(changed.err().map(|e| e.code()), Some("stale_screen"));
    }

    // Two rows with an identical "Delete" button swap: @e2 is still "Delete" at the same place.
    let rows = [
        ("Row A", None, 40.0, 100.0),
        ("Delete", None, 300.0, 100.0),
        ("Row B", None, 40.0, 200.0),
        ("Delete", None, 300.0, 200.0),
    ];
    driver.set_screen(&rows);
    let observed = service
        .observe(NATIVE_UDID, ObserveOptions::default())
        .await
        .unwrap();
    driver.set_screen(&[
        ("Row B", None, 40.0, 100.0),
        ("Delete", None, 300.0, 100.0),
        ("Row A", None, 40.0, 200.0),
        ("Delete", None, 300.0, 200.0),
    ]);
    let swapped = service
        .execute_action(
            NATIVE_UDID,
            "agent",
            press(&observed.observation_id, None, Some(1)),
        )
        .await;
    assert_eq!(swapped.err().map(|e| e.code()), Some("stale_screen"));
    assert_eq!(tapped(), 0, "nothing was tapped on a changed screen");

    // The rows are back where the caller saw them: Row A's "Delete" is pressed.
    driver.set_screen(&rows);
    service
        .execute_action(
            NATIVE_UDID,
            "agent",
            press(&observed.observation_id, None, Some(1)),
        )
        .await
        .unwrap();
    assert_eq!(tapped(), 1);
}

/// A press on an unchanged button still acts in context: when a labelled element around it shows a
/// new value (the recipient of a "Send"), the screen is not the one the caller authorized.
#[tokio::test]
async fn native_ax_press_refuses_when_a_labelled_value_around_the_target_changed() {
    let driver = ContractPhoneDriver::new(NATIVE_UDID);
    let backend = Arc::new(
        NativeRustIosBackend::with_driver(driver.descriptor.clone(), driver.clone()).await,
    );
    let service = PhysicalIosService::new(backend);
    service.set_control_mode(NATIVE_UDID, true).await.unwrap();
    let to_alice = [
        ("Recipient", Some("Alice"), 40.0, 100.0),
        ("Send", None, 40.0, 300.0),
    ];
    driver.set_screen(&to_alice);
    let observed = service
        .observe(NATIVE_UDID, ObserveOptions::default())
        .await
        .unwrap();
    let send = || PhysicalActionRequest {
        command: PhysicalInputCommand::AxPress {
            label: Some("Send".to_owned()),
            index: None,
            ref_id: None,
        },
        expected_observation_id: Some(observed.observation_id.clone()),
        control_lease_id: None,
        call_guard: true,
        banner_guard: false,
        observe_after: false,
        settle_before_observe: false,
        observe_options: None,
        orientation: None,
    };
    let tapped = || {
        driver
            .commands()
            .iter()
            .filter(|command| matches!(command, DriverCommand::Tap { .. }))
            .count()
    };

    driver.set_screen(&[
        ("Recipient", Some("Bob"), 40.0, 100.0),
        ("Send", None, 40.0, 300.0),
    ]);
    let changed = service.execute_action(NATIVE_UDID, "agent", send()).await;
    assert_eq!(changed.err().map(|e| e.code()), Some("stale_screen"));
    assert_eq!(tapped(), 0, "Send was not pressed for Bob");

    driver.set_screen(&to_alice);
    service
        .execute_action(NATIVE_UDID, "agent", send())
        .await
        .unwrap();
    assert_eq!(tapped(), 1);
}

/// An element is the same when its name (label, else text), text, role and place match; a
/// changed value (a recipient, an amount) makes it a different element.
#[test]
fn same_element_needs_the_same_name_text_role_and_place() {
    let element = |label: &str, y: f64, text: Option<&str>| super::ObservedElement {
        ref_id: "@e1".to_owned(),
        label: label.to_owned(),
        text: text.map(str::to_owned),
        role: Some("text_field".to_owned()),
        bbox: NormalizedBox {
            x: 0.1,
            y,
            width: 0.5,
            height: 0.05,
        },
        center: [0.35, y + 0.025],
        source: ElementSource::Ax,
        confidence: None,
    };
    let chosen = element("Search", 0.2, Some("cats"));
    assert!(native_backend::same_element(
        &element("Search", 0.205, Some("cats")),
        &chosen
    ));
    assert!(!native_backend::same_element(
        &element("Search", 0.2, Some("dogs")),
        &chosen
    ));
    assert!(!native_backend::same_element(
        &element("Search", 0.3, Some("cats")),
        &chosen
    ));
    assert!(!native_backend::same_element(
        &element("Delete", 0.2, Some("cats")),
        &chosen
    ));
    let unlabelled = element("", 0.2, Some("Allow"));
    assert!(native_backend::same_element(
        &element("", 0.2, Some("Allow")),
        &unlabelled
    ));
    assert!(!native_backend::same_element(
        &element("", 0.2, Some("Delete")),
        &unlabelled
    ));
}

/// A label or index press needs an observation to bind to; without one native asks for it.
#[tokio::test]
async fn native_ax_press_by_label_without_an_observation_is_stale() {
    let driver = ContractPhoneDriver::new(NATIVE_UDID);
    let backend = Arc::new(
        NativeRustIosBackend::with_driver(driver.descriptor.clone(), driver.clone()).await,
    );
    let service = PhysicalIosService::new(backend);
    service.set_control_mode(NATIVE_UDID, true).await.unwrap();
    let request = PhysicalActionRequest {
        command: PhysicalInputCommand::AxPress {
            label: Some("Continue".to_owned()),
            index: None,
            ref_id: None,
        },
        expected_observation_id: None,
        control_lease_id: None,
        call_guard: true,
        banner_guard: false,
        observe_after: false,
        settle_before_observe: false,
        observe_options: None,
        orientation: None,
    };
    let unobserved = service.execute_action(NATIVE_UDID, "agent", request).await;
    assert_eq!(unobserved.err().map(|e| e.code()), Some("stale_screen"));
    assert!(
        !driver
            .commands()
            .iter()
            .any(|command| matches!(command, DriverCommand::Tap { .. })),
        "nothing was tapped"
    );
}

#[tokio::test]
async fn physical_tap_uses_contact_id_1_dwells_and_lifts_even_on_caller_cancel() {
    let driver = ContractPhoneDriver::new(NATIVE_UDID);
    let backend = Arc::new(
        NativeRustIosBackend::with_driver(driver.descriptor.clone(), driver.clone()).await,
    );

    // A touch acts on a known foreground app: the default sensitive-app guard (#5051) refuses
    // one before anything was observed, and no touch reaches the device.
    let unobserved = backend
        .send_input(
            NATIVE_UDID,
            PhysicalInputCommand::Tap { x: 0.5, y: 0.5 },
            1,
            Orientation::Portrait,
        )
        .await;
    assert_eq!(unobserved.err().map(|e| e.code()), Some("forbidden"));
    assert!(
        driver.live_events().is_empty(),
        "nothing reached the device"
    );
    backend
        .observe(NATIVE_UDID, ObserveOptions::default())
        .await
        .unwrap();

    let started = std::time::Instant::now();
    backend
        .send_input(
            NATIVE_UDID,
            PhysicalInputCommand::Tap { x: 0.5, y: 0.5 },
            1,
            Orientation::Portrait,
        )
        .await
        .unwrap();
    let elapsed = started.elapsed();
    assert!(
        elapsed >= std::time::Duration::from_millis(75),
        "physical tap must dwell before lifting (elapsed={elapsed:?})"
    );
    let events = driver.live_events();
    assert_eq!(events.len(), 2, "touch begin + touch end");
    assert!(matches!(
        events[0],
        LiveInputEvent::TouchBegin { contact_id: 1, .. }
    ));
    assert!(matches!(
        events[1],
        LiveInputEvent::TouchEnd { contact_id: 1, .. }
    ));

    // Caller cancellation during dwell must still lift the finger via the spawned lift task.
    let cancel_backend = Arc::clone(&backend);
    let tap_handle = tokio::spawn(async move {
        cancel_backend
            .send_input(
                NATIVE_UDID,
                PhysicalInputCommand::Tap { x: 0.25, y: 0.25 },
                1,
                Orientation::Portrait,
            )
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    tap_handle.abort();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(1);
    while driver.live_events().len() < 4 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let after_cancel = driver.live_events();
    assert_eq!(
        after_cancel.len(),
        4,
        "spawned lift task must still deliver TouchEnd after caller cancellation"
    );
    assert!(matches!(
        after_cancel[2],
        LiveInputEvent::TouchBegin { contact_id: 1, .. }
    ));
    assert!(matches!(
        after_cancel[3],
        LiveInputEvent::TouchEnd { contact_id: 1, .. }
    ));
}

#[test]
fn physical_ios_launch_rejected_error_mappings_and_http_contract() {
    use axum::http::StatusCode;
    use goat2_phone::{ActionEffect, CommandReceipt, CommandVerdict};

    let err = PhysicalIosError::LaunchRejected;
    assert_eq!(err.code(), "launch_rejected");
    assert_eq!(err.http_status(), StatusCode::CONFLICT);
    assert!(!err.retryable());
    assert!(!err.public_message().is_empty());

    let receipt = CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some("launch_rejected".to_owned()),
        nothing_sent: true,
        detail: serde_json::json!({ "reason": "RAW_INTERNAL_DETAIL" }),
    };
    assert_eq!(
        super::native_backend_map::map_receipt_error(&receipt),
        Err(PhysicalIosError::LaunchRejected)
    );
    assert_eq!(
        super::native_backend_map::map_phone_error(PhoneError::PolicyDenied {
            code: "launch_rejected".to_owned(),
            reason: "RAW_INTERNAL_DETAIL".to_owned(),
        }),
        PhysicalIosError::LaunchRejected
    );
    assert_eq!(
        super::native_backend_uds::uds_error(Some(goat2_phone::UdsError {
            code: "launch_rejected".to_owned(),
            message: "RAW_INTERNAL_DETAIL".to_owned(),
        })),
        PhysicalIosError::LaunchRejected
    );
}
