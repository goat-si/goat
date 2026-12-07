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

const NATIVE_UDID: &str = "00008140-001A2B3C4D5E6F7A";
const NATIVE_OP_TOKEN: &str = "native-operator-bearer-token-32b";
const NATIVE_AGENT_TOKEN: &str = "native-agent-bearer-token-dist00";

struct ContractPhoneDriver {
    descriptor: DeviceDescriptor,
    locked: AtomicBool,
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
        Ok(Observation {
            device_id: device_id.to_owned(),
            snapshot_id: snapshot_id.clone(),
            platform: Platform::PhysicalIos,
            orientation: PhoneOrientation::Portrait,
            foreground_bundle: Some(fg),
            locked: Some(locked),
            secure_screen_detected: self.secure_screen_detected.load(Ordering::SeqCst),
            elements: vec![ObservedElement {
                element_ref: ElementRef::new(snapshot_id, "@e1").unwrap(),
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
        })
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

async fn spawn_native_app(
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

#[test]
fn native_rust_ios_runtime_flag_is_strictly_opt_in() {
    assert!(!native_rust_ios_flag_enabled(None));
    assert!(!native_rust_ios_flag_enabled(Some("")));
    assert!(!native_rust_ios_flag_enabled(Some("0")));
    assert!(!native_rust_ios_flag_enabled(Some("true")));
    assert!(native_rust_ios_flag_enabled(Some("1")));
    if std::env::var("GOAT2_NATIVE_RUST_IOS").is_err() {
        assert!(!native_rust_ios_enabled());
    }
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
