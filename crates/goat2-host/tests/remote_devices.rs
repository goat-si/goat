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
