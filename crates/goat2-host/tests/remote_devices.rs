//! Two-host integration tests for Settings > Devices on another machine over Pen 2
//! (`ui_remote_settings.devices/1`, `PeerRpcBody::UiSettings`): Mac A's window reads and changes Mac B's
//! device setup; the change lands in Mac B's device service only. Setup changes need thread-control
//! trust; workers, voters, phones and older peers are refused.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;
use std::sync::Arc;

use goat2_contracts::ClientFrame;
use goat2_host::ws::peer::{PeerCapability, PeerRole};
use goat2_host::ws::phone::{PhoneFramePolicy, phone_frame_policy};
use goat2_host::ws::router;
use serde_json::{Value, json};

mod remote_settings_support;
use remote_settings_support::*;

async fn command(ws: &mut UiSocket, req_id: &str, mut frame: Value) -> Value {
    frame["reqId"] = json!(req_id);
    send_json(ws, frame).await;
    read_until(ws, |v| {
        v["type"] == "command_result" && v["reqId"] == req_id
    })
    .await
}

fn devices(id: &str, request: Value) -> Value {
    json!({"type": "device_settings", "clientRequestId": id, "request": request, "machine": remote_machine()})
}

/// #5564: Mac B cannot reach usbmuxd. Mac A's window lists Mac B's physical iPhones over Pen 2 and
/// gets the failure with `details.recovery`, so it can name the usbmuxd step for Mac B; any other
/// failure carries no recovery, and neither publishes Mac B's internal detail.
#[tokio::test]
async fn physical_ios_list_recovery_crosses_pen2() {
    use goat2_host_device::physical_ios::{PhysicalIosError, PhysicalIosRecovery};
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;

    mesh.b
        .host
        .devices()
        .set_physical_ios_factory_for_test(Arc::new(|| {
            Err(PhysicalIosError::NeedsSetup(
                PhysicalIosRecovery::UsbmuxdUnreachable,
            ))
        }));
    let res = command(
        &mut ws,
        "pl-1",
        devices("pl-k1", json!({"kind": "physicalIosList"})),
    )
    .await;
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(
        res["error"]["details"]["recovery"], "usbmuxd_unreachable",
        "{res}"
    );
    assert_eq!(
        res["error"]["message"], "Device service unavailable",
        "{res}"
    );

    mesh.b
        .host
        .devices()
        .set_physical_ios_factory_for_test(Arc::new(|| {
            Err(PhysicalIosError::SidecarUnavailable(
                "usbmuxd socket /var/run/usbmuxd is unavailable".into(),
            ))
        }));
    let res = command(
        &mut ws,
        "pl-2",
        devices("pl-k2", json!({"kind": "physicalIosList"})),
    )
    .await;
    assert_eq!(res["ok"], false, "{res}");
    assert!(res["error"]["details"].is_null(), "{res}");
    assert!(!res.to_string().contains("/var/run"), "{res}");
    mesh.close().await;
}

#[tokio::test]
async fn host_status_advertises_remote_devices() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    send_json(
        &mut ws,
        json!({"type": "subscribe_host_status", "subId": "hs"}),
    )
    .await;
    let frame = read_until(&mut ws, |v| {
        v["type"] == "host_status" && v["subId"] == "hs"
    })
    .await;
    assert_eq!(frame["remoteDevices"], true, "{frame}");
    mesh.close().await;
}

#[tokio::test]
async fn device_setup_is_read_and_changed_on_the_target_only() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    let home_before = mesh.a.host.devices().state().await;
    let before = command(&mut ws, "s-1", devices("s-k1", json!({"kind": "state"}))).await;
    assert_eq!(before["ok"], true, "{before}");
    let wanted = !before["value"]["deviceSettings"]["blockSensitiveApps"]
        .as_bool()
        .unwrap();

    let changed = command(
        &mut ws,
        "c-1",
        devices(
            "c-k1",
            json!({"kind": "configure",
        "onboardingCompleted": true, "blockSensitiveApps": wanted}),
        ),
    )
    .await;
    assert_eq!(changed["ok"], true, "{changed}");
    assert_eq!(
        changed["value"]["deviceSettings"]["blockSensitiveApps"], wanted,
        "{changed}"
    );
    assert_eq!(
        changed["value"]["deviceSettings"]["onboardingCompleted"], true,
        "{changed}"
    );

    // Mac B's own service has it; Mac A's is unchanged.
    let b_state = mesh.b.host.devices().state().await;
    assert_eq!(b_state.block_sensitive_apps, wanted);
    assert!(b_state.onboarding_completed);
    let home_after = mesh.a.host.devices().state().await;
    assert_eq!(
        home_after.block_sensitive_apps,
        home_before.block_sensitive_apps
    );
    assert_eq!(
        home_after.onboarding_completed,
        home_before.onboarding_completed
    );
    // A late repeat of the same change replays its first answer: it never undoes a later change.
    let undo = command(
        &mut ws,
        "c-undo",
        devices(
            "c-k-undo",
            json!({"kind": "configure", "blockSensitiveApps": !wanted}),
        ),
    )
    .await;
    assert_eq!(undo["ok"], true, "{undo}");
    assert_eq!(
        mesh.b.host.devices().state().await.block_sensitive_apps,
        !wanted
    );
    let late = command(
        &mut ws,
        "c-late",
        devices(
            "c-k1",
            json!({"kind": "configure",
        "onboardingCompleted": true, "blockSensitiveApps": wanted}),
        ),
    )
    .await;
    assert_eq!(late["ok"], true, "{late}");
    assert_eq!(
        mesh.b.host.devices().state().await.block_sensitive_apps,
        !wanted,
        "replayed, not run again"
    );
    let redo = command(
        &mut ws,
        "c-redo",
        devices(
            "c-k-redo",
            json!({"kind": "configure", "blockSensitiveApps": wanted}),
        ),
    )
    .await;
    assert_eq!(redo["ok"], true, "{redo}");
    let read = command(&mut ws, "s-2", devices("s-k2", json!({"kind": "state"}))).await;
    assert_eq!(
        read["value"]["deviceSettings"]["blockSensitiveApps"], wanted,
        "{read}"
    );

    // Without thread control on Mac B: reads stay, setup changes are refused.
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ControlThreads);
    let still = command(&mut ws, "s-3", devices("s-k3", json!({"kind": "state"}))).await;
    assert_eq!(still["ok"], true, "{still}");
    for (req, request) in [
        (
            "c-2",
            json!({"kind": "configure", "blockSensitiveApps": !wanted}),
        ),
        (
            "pc-2",
            json!({"kind": "physicalIosControlMode", "udid": "00008110-TEST", "allowControl": true}),
        ),
    ] {
        let res = command(&mut ws, req, devices(&format!("{req}-k"), request)).await;
        assert_eq!(res["ok"], false, "{req} without thread control: {res}");
    }
    assert_eq!(
        mesh.b.host.devices().state().await.block_sensitive_apps,
        wanted
    );
    mesh.close().await;
}

#[tokio::test]
async fn devices_deny_worker_voter_and_phone_peers() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    let before = mesh.b.host.devices().state().await.block_sensitive_apps;
    for (label, role) in [
        ("worker", PeerRole::Worker),
        ("voter", PeerRole::Voter),
        ("phone", PeerRole::Phone),
    ] {
        mesh.access.set_member_role("node-a", role);
        for (kind, request) in [
            ("state", json!({"kind": "state"})),
            (
                "configure",
                json!({"kind": "configure", "blockSensitiveApps": !before}),
            ),
        ] {
            let res = command(
                &mut ws,
                &format!("{kind}-{label}"),
                devices(&format!("{kind}-{label}-k"), request),
            )
            .await;
            assert_eq!(res["ok"], false, "{label} {kind} must be denied: {res}");
        }
    }
    assert_eq!(
        mesh.b.host.devices().state().await.block_sensitive_apps,
        before
    );
    for raw in [
        json!({"type": "device_settings", "reqId": "r", "clientRequestId": "c", "request": {"kind": "state"}, "machine": remote_machine()}),
        json!({"type": "device_settings", "reqId": "r", "clientRequestId": "c", "request": {"kind": "state"}}),
    ] {
        let frame: ClientFrame = serde_json::from_value(raw).unwrap();
        assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
    }
    mesh.close().await;
}

/// A target that does not advertise Devices answers `remote_outdated` before the request leaves.
#[tokio::test]
async fn devices_on_peer_without_capability_is_remote_outdated() {
    let a = open_test_host("device-a", "Mac A").await;
    a.host.set_peer_dialer(Arc::new(DropAfterReceiveDialer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app_router = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app_router).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let res = command(
        &mut ws,
        "old",
        devices(
            "k1",
            json!({"kind": "configure", "blockSensitiveApps": true}),
        ),
    )
    .await;
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["reason"], "remote_outdated", "{res}");
    a.host.shutdown().await;
    server.abort();
}

// ---- Pen 2 phone relay (ui_remote_settings.devices.phone_relay/1) ----

const SIM: &str = "11111111-2222-3333-4444-555555555555";
const EMU: &str = "emulator-5554";

const PLAIN_WINDOWS: &str =
    "  Window #3 Window{a1 u0 com.example/.Main}:\n    fl=LAYOUT_IN_SCREEN HARDWARE_ACCELERATED\n";
const SECURE_WINDOWS: &str = "  Window #3 Window{a1 u0 com.example/.Main}:\n    fl=LAYOUT_IN_SCREEN HARDWARE_ACCELERATED\n  Window #4 Window{b2 u0 com.bank/.Pin}:\n    fl=LAYOUT_IN_SCREEN SECURE\n";

/// What Mac B's emulator answers to `dumpsys window windows`, read by read: each read takes the
/// first entry while more than one is left, then repeats the last (`None`: adb gave no answer).
type Dumpsys = Arc<std::sync::Mutex<Vec<Option<String>>>>;

fn set_dumpsys(dumpsys: &Dumpsys, reads: &[Option<&str>]) {
    *dumpsys.lock().unwrap() = reads.iter().map(|r| r.map(str::to_owned)).collect();
}

/// A mesh whose Mac B runs its device service over a fake device hub with one booted iOS
/// Simulator and one booted Android emulator (no secure window); Mac A has none of them.
async fn phone_mesh() -> (
    Mesh,
    Arc<goat2_host_device::test_support::FakeDeviceHost>,
    tempfile::TempDir,
    Dumpsys,
) {
    use goat2_host_device::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
    let fake = FakeDeviceHost::with_android(vec![
        FakeHubDevice::ios(SIM, "iPhone 17").booted(),
        FakeHubDevice::android(EMU, "Pixel 9").booted(),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let service = goat2_host_device::DeviceService::with_host(
        dir.path().to_path_buf(),
        "ui-token".into(),
        fake.clone(),
    );
    enable_device_support(&service, false).await;
    let dumpsys: Dumpsys = Arc::new(std::sync::Mutex::new(vec![Some(PLAIN_WINDOWS.into())]));
    let reads = dumpsys.clone();
    // Mac B's emulator: `dumpsys` as scripted, `screencap` a 40x80 picture.
    service.set_android_adb_probe_for_test(Arc::new(move |serial, read| {
        assert_eq!(serial, EMU);
        match read {
            goat2_host_device::AndroidRead::Screencap => {
                Some(goat2_host_device::test_support::real_png(40, 80, ""))
            }
            goat2_host_device::AndroidRead::Windows => {
                let mut reads = reads.lock().unwrap();
                let next = if reads.len() > 1 {
                    reads.remove(0)
                } else {
                    reads.first().cloned().flatten()
                };
                next.map(String::into_bytes)
            }
            // No hardware serial for the fake phone: automatic USB grants keep none (plan 2026-12-09 S12).
            goat2_host_device::AndroidRead::HardwareSerial => None,
        }
    }));
    let devices = service.clone();
    let mesh = Mesh::with_b_options(move |opts| opts.devices = Some(devices)).await;
    (mesh, fake, dir, dumpsys)
}

fn phone_frame(id: &str, device: &str) -> Value {
    devices(id, json!({"kind": "phoneFrame", "deviceId": device}))
}

fn phone_input(id: &str, device: &str, input: Value) -> Value {
    devices(
        id,
        json!({"kind": "phoneInput", "deviceId": device, "input": input}),
    )
}

#[tokio::test]
async fn phone_frame_is_relayed_from_the_target_without_metadata() {
    use base64::Engine as _;
    let (mesh, fake, _dir, _dumpsys) = phone_mesh().await;
    fake.hub()
        .set_screenshot(goat2_host_device::test_support::real_png(
            60,
            120,
            "hunter2-metadata",
        ));
    let mut ws = mesh.connect().await;
    let res = command(&mut ws, "f-1", phone_frame("f-k1", SIM)).await;
    assert_eq!(res["ok"], true, "{res}");
    let answer = &res["value"]["deviceSettings"];
    assert_eq!(answer["secureScreen"], false, "{res}");
    let frame = &answer["frame"];
    assert_eq!(frame["mimeType"], "image/jpeg", "{res}");
    assert_eq!(frame["width"], 60, "{res}");
    assert_eq!(frame["height"], 120, "{res}");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(frame["dataBase64"].as_str().unwrap())
        .unwrap();
    assert_eq!(&bytes[..2], &[0xFF, 0xD8], "a JPEG");
    assert!(
        !bytes.windows(7).any(|w| w == b"hunter2"),
        "PNG text chunks never cross"
    );
    assert!(
        fake.hub().log().screenshots.iter().any(|d| d == SIM),
        "Mac B's hub took the picture"
    );
    mesh.close().await;
}

#[tokio::test]
async fn phone_input_and_escape_reach_the_target_device() {
    let (mesh, fake, _dir, _dumpsys) = phone_mesh().await;
    let mut ws = mesh.connect().await;
    for (req, device, input) in [
        ("tap", SIM, json!({"type": "tap", "x": 5000, "y": 2500})),
        ("esc", SIM, json!({"type": "pressKey", "key": "Escape"})),
        ("rel", SIM, json!({"type": "releaseHid"})),
        ("a-esc", EMU, json!({"type": "pressKey", "key": "Escape"})),
        (
            "a-swipe",
            EMU,
            json!({"type": "swipe", "x1": 5000, "y1": 8000, "x2": 5000, "y2": 2000, "durationMs": 50}),
        ),
    ] {
        let res = command(
            &mut ws,
            req,
            phone_input(&format!("{req}-k"), device, input),
        )
        .await;
        assert_eq!(res["ok"], true, "{req}: {res}");
        assert_eq!(
            res["value"]["deviceSettings"]["accepted"], true,
            "{req}: {res}"
        );
    }
    let inputs = fake.hub().log().ws_inputs;
    let on = |path: &str| -> Vec<String> {
        inputs
            .iter()
            .filter(|(p, _)| p.starts_with(path))
            .map(|(_, m)| m.clone())
            .collect()
    };
    let sim = on(&format!("/vendor/serve-sim/helper/ws?device={SIM}"));
    assert!(
        sim.contains(&r#"bin:03:{"type":"begin","x":0.5,"y":0.25}"#.to_owned())
            && sim.contains(&r#"bin:03:{"type":"end","x":0.5,"y":0.25}"#.to_owned()),
        "tap as a serve-sim touch: {inputs:?}"
    );
    assert!(
        sim.contains(&r#"bin:06:{"type":"down","usage":41}"#.to_owned())
            && sim.contains(&r#"bin:06:{"type":"up","usage":41}"#.to_owned()),
        "Escape as HID usage 41: {inputs:?}"
    );
    let emu = on(&format!("/vendor/serve-emu/ws?device={EMU}"));
    assert!(
        emu.contains(&r#"{"type":"back"}"#.to_owned()),
        "Escape is Android back: {inputs:?}"
    );
    assert!(
        emu.first()
            .is_some_and(|m| m.contains(r#""action":"down""#))
            || emu.iter().any(|m| m.contains(r#""action":"down""#)),
        "swipe starts with a touch down: {inputs:?}"
    );
    assert!(
        emu.iter().any(|m| m.contains(r#""action":"up""#)),
        "swipe ends with a touch up: {inputs:?}"
    );
    mesh.close().await;
}

#[tokio::test]
async fn phone_relay_withholds_unconfirmed_android_pixels_and_refuses_bad_input() {
    let (mesh, fake, _dir, dumpsys) = phone_mesh().await;
    fake.hub()
        .set_screenshot(goat2_host_device::test_support::real_png(40, 80, ""));
    let mut ws = mesh.connect().await;
    // No adb answer for the emulator: FLAG_SECURE cannot be ruled out, so no pixels and no input.
    set_dumpsys(&dumpsys, &[None]);
    let res = command(&mut ws, "af", phone_frame("af-k", EMU)).await;
    assert_eq!(res["ok"], true, "{res}");
    let answer = &res["value"]["deviceSettings"];
    assert_eq!(answer["secureScreen"], true, "{res}");
    assert_eq!(answer["reason"], "secure_state_unknown", "{res}");
    assert!(answer.get("frame").is_none(), "{res}");
    let res = command(
        &mut ws,
        "ai",
        phone_input("ai-k", EMU, json!({"type": "pressKey", "key": "Escape"})),
    )
    .await;
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["reason"], "secure_state_unknown", "{res}");
    assert!(
        fake.hub().log().ws_inputs.is_empty(),
        "nothing reached the emulator"
    );
    for (req, input) in [
        ("far", json!({"type": "tap", "x": 10001, "y": 0})),
        ("key", json!({"type": "pressKey", "key": "\u{7}"})),
        ("ios-back", json!({"type": "button", "name": "back"})),
    ] {
        let res = command(&mut ws, req, phone_input(&format!("{req}-k"), SIM, input)).await;
        assert_eq!(res["ok"], false, "{req}: {res}");
    }
    mesh.close().await;
}

#[tokio::test]
async fn phone_relay_needs_thread_control_and_denies_narrow_roles() {
    let (mesh, fake, _dir, _dumpsys) = phone_mesh().await;
    let mut ws = mesh.connect().await;
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ControlThreads);
    let still = command(&mut ws, "s", devices("s-k", json!({"kind": "state"}))).await;
    assert_eq!(still["ok"], true, "plain state reads stay: {still}");
    for (req, frame) in [
        ("f", phone_frame("f-k", SIM)),
        (
            "i",
            phone_input("i-k", SIM, json!({"type": "pressKey", "key": "Escape"})),
        ),
    ] {
        let res = command(&mut ws, req, frame).await;
        assert_eq!(res["ok"], false, "{req} without thread control: {res}");
        assert_eq!(res["error"]["reason"], "not_allowed", "{res}");
    }
    for (label, role) in [
        ("worker", PeerRole::Worker),
        ("voter", PeerRole::Voter),
        ("phone", PeerRole::Phone),
    ] {
        mesh.access.set_member_role("node-a", role);
        let res = command(
            &mut ws,
            &format!("f-{label}"),
            phone_frame(&format!("f-{label}-k"), SIM),
        )
        .await;
        assert_eq!(res["ok"], false, "{label}: {res}");
    }
    let log = fake.hub().log();
    assert!(log.screenshots.is_empty(), "{log:?}");
    assert!(log.ws_inputs.is_empty(), "{log:?}");
    mesh.close().await;
}

/// A target with Settings > Devices but without the phone relay answers `remote_outdated` before the
/// request leaves; its plain device reads still go out.
#[tokio::test]
async fn phone_relay_on_peer_without_capability_is_remote_outdated() {
    let a = open_test_host("device-a", "Mac A").await;
    a.host.set_peer_dialer(Arc::new(CapsDialer(vec![
        "cards",
        goat2_host::ws::peer::MESH_CAP_REMOTE_DISPATCH,
        goat2_host::ws::peer::MESH_CAP_UI_REMOTE_SETTINGS,
        goat2_host::ws::peer::MESH_CAP_UI_REMOTE_DEVICES,
    ])));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app_router = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app_router).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    for (req, frame) in [
        ("f", phone_frame("f-k", SIM)),
        (
            "i",
            phone_input("i-k", SIM, json!({"type": "pressKey", "key": "Escape"})),
        ),
    ] {
        let res = command(&mut ws, req, frame).await;
        assert_eq!(res["ok"], false, "{res}");
        assert_eq!(res["error"]["reason"], "remote_outdated", "{req}: {res}");
        assert!(
            res["error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("phone")),
            "{res}"
        );
    }
    a.host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn android_secure_window_withholds_pixels_and_refuses_input() {
    let (mesh, fake, _dir, dumpsys) = phone_mesh().await;
    fake.hub()
        .set_screenshot(goat2_host_device::test_support::real_png(40, 80, ""));
    let mut ws = mesh.connect().await;
    let plain = command(&mut ws, "p", phone_frame("p-k", EMU)).await;
    assert_eq!(
        plain["value"]["deviceSettings"]["secureScreen"], false,
        "{plain}"
    );
    assert_eq!(
        plain["value"]["deviceSettings"]["frame"]["width"], 40,
        "{plain}"
    );
    assert!(
        !fake.hub().log().screenshots.iter().any(|d| d == EMU),
        "Android pictures come from screencap, never the hub"
    );

    // A secure overlay (not focused) is up: no pixels, and input is refused before it is sent.
    set_dumpsys(&dumpsys, &[Some(SECURE_WINDOWS)]);
    let secure = command(&mut ws, "s", phone_frame("s-k", EMU)).await;
    assert_eq!(
        secure["value"]["deviceSettings"]["secureScreen"], true,
        "{secure}"
    );
    assert_eq!(
        secure["value"]["deviceSettings"]["reason"], "secure_screen_active",
        "{secure}"
    );
    assert!(secure["value"]["deviceSettings"].get("frame").is_none());
    let input = command(
        &mut ws,
        "si",
        phone_input("si-k", EMU, json!({"type": "tap", "x": 5000, "y": 5000})),
    )
    .await;
    assert_eq!(input["ok"], false, "{input}");
    assert_eq!(input["error"]["reason"], "secure_screen_active", "{input}");
    assert!(
        input["error"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("secure_screen_active")),
        "the code the Device tab latches on: {input}"
    );

    // The windows changed while the picture was taken (a secure window may have come and gone).
    set_dumpsys(
        &dumpsys,
        &[
            Some(PLAIN_WINDOWS),
            Some(
                SECURE_WINDOWS
                    .replace("SECURE", "HARDWARE_ACCELERATED")
                    .as_str(),
            ),
            Some(PLAIN_WINDOWS),
        ],
    );
    let changed = command(&mut ws, "c", phone_frame("c-k", EMU)).await;
    assert_eq!(
        changed["value"]["deviceSettings"]["secureScreen"], true,
        "{changed}"
    );
    assert_eq!(
        changed["value"]["deviceSettings"]["reason"], "secure_state_unknown",
        "{changed}"
    );
    assert!(
        fake.hub().log().ws_inputs.is_empty(),
        "nothing reached the emulator"
    );
    mesh.close().await;
}

#[tokio::test]
async fn rotated_simulator_input_is_remapped_and_unavailable_input_is_refused() {
    let (mesh, fake, _dir, _dumpsys) = phone_mesh().await;
    let mut ws = mesh.connect().await;
    fake.hub()
        .set_sim_screen(json!({"width": 390, "height": 844, "orientation": "landscape_left"}));
    let tap = json!({"type": "tap", "x": 5000, "y": 2500});
    let res = command(&mut ws, "rot", phone_input("rot-k", SIM, tap.clone())).await;
    assert_eq!(res["ok"], true, "{res}");
    let inputs = fake.hub().log().ws_inputs;
    assert!(
        inputs
            .iter()
            .any(|(_, m)| m == r#"bin:03:{"type":"begin","x":0.25,"y":0.5}"#),
        "picture point remapped into the raw framebuffer: {inputs:?}"
    );
    fake.hub().set_sim_screen(
        json!({"width": 390, "height": 844, "orientation": "portrait", "inputUnavailable": true}),
    );
    let before = fake.hub().log().ws_inputs.len();
    let res = command(&mut ws, "un", phone_input("un-k", SIM, tap)).await;
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["reason"], "input_unavailable", "{res}");
    assert_eq!(fake.hub().log().ws_inputs.len(), before, "nothing was sent");
    mesh.close().await;
}

#[tokio::test]
async fn input_without_the_hubs_close_answer_is_unknown_outcome() {
    let (mesh, fake, _dir, _dumpsys) = phone_mesh().await;
    let mut ws = mesh.connect().await;
    fake.hub().reset_input_sockets_on_close(true);
    for (req, device) in [("ios", SIM), ("android", EMU)] {
        let res = command(
            &mut ws,
            req,
            phone_input(
                &format!("{req}-k"),
                device,
                json!({"type": "tap", "x": 1, "y": 1}),
            ),
        )
        .await;
        assert_eq!(res["ok"], false, "{req}: {res}");
        assert_eq!(res["error"]["reason"], "unknown_outcome", "{req}: {res}");
        assert_eq!(res["error"]["retryable"], true, "{req}: {res}");
    }
    mesh.close().await;
}

fn set_devices_access(mesh: &Mesh, mode: goat2_contracts::LiveAccessMode) {
    mesh.b
        .host
        .settings_store()
        .update(|s| s.remote_live_access.devices = mode)
        .unwrap();
}

#[tokio::test]
async fn owner_advertises_live_access_once_it_enforces_it() {
    let (mesh, _fake, _dir, _dumpsys) = phone_mesh().await;
    let hello = goat2_host::ws::peer::hello_for_host(&mesh.b.host);
    assert!(
        hello
            .capabilities
            .iter()
            .any(|c| c == goat2_contracts::LIVE_ACCESS_CAPABILITY),
        "{:?}",
        hello.capabilities
    );
    mesh.close().await;
}

#[tokio::test]
async fn devices_view_refuses_phone_input_and_off_refuses_the_picture() {
    use goat2_contracts::LiveAccessMode;
    let (mesh, fake, _dir, _dumpsys) = phone_mesh().await;
    fake.hub()
        .set_screenshot(goat2_host_device::test_support::real_png(60, 120, ""));
    let mut ws = mesh.connect().await;
    set_devices_access(&mesh, LiveAccessMode::View);
    let frame = command(&mut ws, "v-f", phone_frame("v-fk", SIM)).await;
    assert_eq!(frame["ok"], true, "view still shows the picture: {frame}");
    let input = command(
        &mut ws,
        "v-i",
        phone_input("v-ik", SIM, json!({"type": "tap", "x": 1, "y": 1})),
    )
    .await;
    assert_eq!(input["ok"], false, "{input}");
    assert_eq!(input["error"]["reason"], "live_access_view_only", "{input}");

    set_devices_access(&mesh, LiveAccessMode::Off);
    let frame = command(&mut ws, "o-f", phone_frame("o-fk", SIM)).await;
    assert_eq!(frame["ok"], false, "{frame}");
    assert_eq!(frame["error"]["reason"], "live_access_off", "{frame}");
    assert!(
        fake.hub().log().ws_inputs.is_empty(),
        "no input reached the device: {:?}",
        fake.hub().log().ws_inputs
    );

    // Raised again: control works as before.
    set_devices_access(&mesh, LiveAccessMode::Control);
    let input = command(
        &mut ws,
        "c-i",
        phone_input("c-ik", SIM, json!({"type": "tap", "x": 1, "y": 1})),
    )
    .await;
    assert_eq!(input["ok"], true, "{input}");
    mesh.close().await;
}

#[tokio::test]
async fn an_input_admitted_before_an_opt_out_never_reaches_the_device() {
    use goat2_contracts::LiveAccessMode;
    let (mesh, fake, _dir, _dumpsys) = phone_mesh().await;
    // Mac B's emulator: the secure-state read that input does after admission is where the person
    // on Mac B lowers devices to view, so the input is already admitted and in flight.
    let store = mesh.b.host.settings_store().clone();
    mesh.b
        .host
        .devices()
        .set_android_adb_probe_for_test(Arc::new(move |_serial, read| match read {
            goat2_host_device::AndroidRead::Windows => {
                store
                    .update(|s| s.remote_live_access.devices = LiveAccessMode::View)
                    .unwrap();
                Some(PLAIN_WINDOWS.as_bytes().to_vec())
            }
            goat2_host_device::AndroidRead::Screencap => None,
            goat2_host_device::AndroidRead::HardwareSerial => None,
        }));
    let mut ws = mesh.connect().await;
    let res = command(
        &mut ws,
        "late",
        phone_input("late-k", EMU, json!({"type": "pressKey", "key": "Escape"})),
    )
    .await;
    assert_eq!(res["ok"], false, "{res}");
    let reason = res["error"]["reason"].as_str().unwrap_or_default();
    assert!(reason.starts_with("live_access_"), "{res}");
    assert!(
        fake.hub().log().ws_inputs.is_empty(),
        "the fenced input never reached the hub: {:?}",
        fake.hub().log().ws_inputs
    );
    mesh.close().await;
}
