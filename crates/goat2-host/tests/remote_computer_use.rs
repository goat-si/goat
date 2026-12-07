//! Two-host integration tests for Settings > Computer use on another machine over Pen 2
//! (`ui_remote_settings.computer_use/1`, `PeerRpcBody::UiSettings`): Mac A's window reads Mac B's
//! computer-use permissions and lists and revokes always-allowed apps on Mac B's threads. Thread
//! actions need thread-control trust; workers, voters, phones and older peers are refused.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;
use std::sync::Arc;

use goat2_contracts::ClientFrame;
use goat2_host::api::WsHost;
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

fn perms(id: &str) -> Value {
    json!({"type": "computer_use_permissions", "clientRequestId": id, "machine": remote_machine()})
}

/// Mac B: computer use turned off (Mac A keeps it on), and one thread of its own.
async fn mac_b_setup(mesh: &Mesh) -> String {
    WsHost::command(
        &mesh.b.host,
        serde_json::from_value::<ClientFrame>(json!({
            "type": "update_settings", "reqId": "off", "clientRequestId": "off", "computerUseEnabled": false
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    let cwd = mesh.b.data_dir().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    WsHost::command(
        &mesh.b.host,
        serde_json::from_value::<ClientFrame>(json!({
            "type": "start_thread", "reqId": "t", "clientRequestId": "t", "kind": "user", "title": "On Mac B",
            "cwd": cwd, "modelSelection": {"instanceId": "codex", "model": "test-model"}, "runtimeMode": "full-access"
        }))
        .unwrap(),
    )
    .await
    .unwrap()
    .thread_id
    .unwrap()
    .as_str()
    .to_owned()
}

#[tokio::test]
async fn host_status_advertises_remote_computer_use() {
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
    assert_eq!(frame["remoteComputerUse"], true, "{frame}");
    mesh.close().await;
}

#[tokio::test]
async fn permissions_and_allowed_apps_are_read_and_revoked_on_the_target() {
    // Mac B keeps computer-use grants (a desk); Mac A has none.
    let mesh = Mesh::with_b_options(|opts| {
        opts.cua_desk = Some(Arc::new(goat2_host::cua::desk::HostDesk::default()));
    })
    .await;
    let thread = mac_b_setup(&mesh).await;
    let mut ws = mesh.connect().await;

    // Mac B's permissions: computer use is off there (on here).
    let remote = command(&mut ws, "p-1", perms("p-k1")).await;
    assert_eq!(remote["ok"], true, "{remote}");
    assert_eq!(
        remote["value"]["computerUsePermissions"]["enabled"], false,
        "{remote}"
    );
    let home = command(
        &mut ws,
        "p-home",
        json!({"type": "computer_use_permissions", "clientRequestId": "p-home"}),
    )
    .await;
    assert_eq!(
        home["value"]["computerUsePermissions"]["enabled"], true,
        "{home}"
    );

    // Mac B's thread: its allowed apps are listed and revoked there.
    let listed = command(
        &mut ws,
        "l-1",
        json!({"type": "list_computer_use_apps", "clientRequestId": "l-k1",
        "threadId": thread, "machine": remote_machine()}),
    )
    .await;
    assert_eq!(listed["ok"], true, "{listed}");
    assert!(
        listed["value"]["computerUseApps"]["apps"].is_array(),
        "{listed}"
    );
    let revoked = command(
        &mut ws,
        "r-1",
        json!({"type": "revoke_computer_use_app", "clientRequestId": "r-k1",
        "threadId": thread, "app": "Notes", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(revoked["ok"], true, "{revoked}");
    // The same thread id is unknown here: it was answered by Mac B.
    let here = command(
        &mut ws,
        "l-home",
        json!({"type": "list_computer_use_apps", "clientRequestId": "l-home", "threadId": thread}),
    )
    .await;
    assert_eq!(here["ok"], false, "{here}");

    // Without thread control on Mac B: the permissions read stays, the thread actions are refused.
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ControlThreads);
    let read = command(&mut ws, "p-2", perms("p-k2")).await;
    assert_eq!(read["ok"], true, "{read}");
    for (req, frame) in [
        (
            "l-2",
            json!({"type": "list_computer_use_apps", "clientRequestId": "l-k2", "threadId": thread, "machine": remote_machine()}),
        ),
        (
            "r-2",
            json!({"type": "revoke_computer_use_app", "clientRequestId": "r-k2", "threadId": thread, "app": "Notes", "machine": remote_machine()}),
        ),
    ] {
        let res = command(&mut ws, req, frame).await;
        assert_eq!(res["ok"], false, "{req} without thread control: {res}");
    }
    mesh.close().await;
}

#[tokio::test]
async fn computer_use_denies_worker_voter_and_phone_peers() {
    let mesh = Mesh::new().await;
    let thread = mac_b_setup(&mesh).await;
    let mut ws = mesh.connect().await;
    for (label, role) in [
        ("worker", PeerRole::Worker),
        ("voter", PeerRole::Voter),
        ("phone", PeerRole::Phone),
    ] {
        mesh.access.set_member_role("node-a", role);
        for (kind, frame) in [
            ("perms", perms(&format!("p-{label}"))),
            (
                "revoke",
                json!({"type": "revoke_computer_use_app", "clientRequestId": format!("r-{label}"),
                "threadId": thread, "app": "Notes", "machine": remote_machine()}),
            ),
        ] {
            let res = command(&mut ws, &format!("{kind}-{label}"), frame).await;
            assert_eq!(res["ok"], false, "{label} {kind} must be denied: {res}");
        }
    }
    for raw in [
        json!({"type": "computer_use_permissions", "reqId": "r", "clientRequestId": "c", "machine": remote_machine()}),
        json!({"type": "list_computer_use_apps", "reqId": "r", "clientRequestId": "c", "threadId": "t1", "machine": remote_machine()}),
        json!({"type": "revoke_computer_use_app", "reqId": "r", "clientRequestId": "c", "threadId": "t1", "app": "Notes", "machine": remote_machine()}),
    ] {
        let frame: ClientFrame = serde_json::from_value(raw).unwrap();
        assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
    }
    mesh.close().await;
}

/// A target that does not advertise Computer use answers `remote_outdated` before the request
/// leaves this host.
#[tokio::test]
async fn computer_use_on_peer_without_capability_is_remote_outdated() {
    let a = open_test_host("device-a", "Mac A").await;
    a.host.set_peer_dialer(Arc::new(DropAfterReceiveDialer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app_router = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app_router).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    for (req, frame) in [
        ("old-perms", perms("k1")),
        (
            "old-revoke",
            json!({"type": "revoke_computer_use_app", "clientRequestId": "k2", "threadId": "t1", "app": "Notes", "machine": remote_machine()}),
        ),
    ] {
        let res = command(&mut ws, req, frame).await;
        assert_eq!(res["ok"], false, "{res}");
        assert_eq!(res["error"]["reason"], "remote_outdated", "{res}");
    }
    a.host.shutdown().await;
    server.abort();
}
