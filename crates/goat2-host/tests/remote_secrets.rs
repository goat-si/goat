//! Two-host integration tests for Settings > Security & System > Secrets on another machine over Pen 2
//! (`ui_remote_settings.secrets/1`, `PeerRpcBody::UiSettings`): Mac A's window lists, creates, rotates and
//! revokes secrets in Mac B's vault. A value typed at Mac A goes to Mac B once: it is stored only there and
//! never comes back in a reply, never lands in Mac A's store or logs. Secrets need thread-control trust;
//! workers, voters, phones and older peers are refused.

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

const TYPED: &str = "homeTypedVaultValue-7731-alpha";
const ROTATED: &str = "homeTypedVaultValue-7731-bravo";

/// True when any file under `dir` holds `needle` (settings, secret stores, logs, the event store).
fn tree_contains(dir: &std::path::Path, needle: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => tree_contains(&path, needle),
            Ok(t) if t.is_file() => std::fs::read(&path)
                .map(|bytes| bytes.windows(needle.len()).any(|w| w == needle.as_bytes()))
                .unwrap_or(false),
            _ => false,
        }
    })
}

async fn command(ws: &mut UiSocket, req_id: &str, mut frame: Value) -> Value {
    frame["reqId"] = json!(req_id);
    send_json(ws, frame).await;
    read_until(ws, |v| {
        v["type"] == "command_result" && v["reqId"] == req_id
    })
    .await
}

async fn local_secrets(host: &goat2_host::core::Host, key: &str) -> Vec<Value> {
    let reply = WsHost::command(
        host,
        serde_json::from_value::<ClientFrame>(json!({
            "type": "list_secrets", "reqId": "own", "clientRequestId": key
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    serde_json::to_value(reply).unwrap()["secrets"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn create(key: &str) -> Value {
    json!({"type": "create_secret", "clientRequestId": key, "name": "DEPLOY_KEY_7731",
        "scope": "global", "description": "Staging deploys", "value": TYPED,
        "machine": remote_machine()})
}

#[tokio::test]
async fn host_status_advertises_remote_secrets() {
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
    assert_eq!(frame["remoteSecrets"], true, "{frame}");
    mesh.close().await;
}

#[tokio::test]
async fn secrets_are_kept_on_the_target_and_their_values_never_come_back() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    let mut seen = Vec::new();

    let created = command(&mut ws, "c-1", create("c-k1")).await;
    assert_eq!(created["ok"], true, "{created}");
    seen.push(created.to_string());
    // Secret commands skip the request-key store on every host (a raw value is never cached), so a
    // retry of the same create answers already_exists and Mac B still holds one secret of that name.
    let again = command(&mut ws, "c-1b", create("c-k1")).await;
    assert_eq!(again["error"]["reason"], "already_exists", "{again}");
    seen.push(again.to_string());

    let listed = command(
        &mut ws,
        "l-1",
        json!({"type": "list_secrets", "clientRequestId": "l-k1", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(listed["ok"], true, "{listed}");
    seen.push(listed.to_string());
    let entry = listed["value"]["secrets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "DEPLOY_KEY_7731")
        .cloned()
        .expect("secret listed from Mac B");
    let id = entry["id"].as_str().unwrap().to_owned();

    let rotated = command(
        &mut ws,
        "r-1",
        json!({"type": "rotate_secret", "clientRequestId": "r-k1", "id": id, "value": ROTATED,
        "machine": remote_machine()}),
    )
    .await;
    assert_eq!(rotated["ok"], true, "{rotated}");
    seen.push(rotated.to_string());

    // Mac B's vault has it; Mac A's has none.
    assert!(
        local_secrets(&mesh.b.host, "b-list")
            .await
            .iter()
            .any(|s| s["id"] == json!(id)),
        "the secret is in Mac B's vault"
    );
    assert!(
        !local_secrets(&mesh.a.host, "a-list")
            .await
            .iter()
            .any(|s| s["name"] == "DEPLOY_KEY_7731"),
        "nothing lands in Mac A's vault"
    );
    // The typed values never come back to Mac A, and never land in its data folder.
    for frame in &seen {
        assert!(
            !frame.contains(TYPED) && !frame.contains(ROTATED),
            "echoed: {frame}"
        );
    }
    for value in [TYPED, ROTATED] {
        assert!(
            !tree_contains(mesh.a.data_dir(), value),
            "Mac A's store or logs hold a typed value"
        );
    }

    let revoked = command(
        &mut ws,
        "v-1",
        json!({"type": "revoke_secret", "clientRequestId": "v-k1", "id": id, "machine": remote_machine()}),
    )
    .await;
    assert_eq!(revoked["ok"], true, "{revoked}");
    assert!(
        !local_secrets(&mesh.b.host, "b-list-2")
            .await
            .iter()
            .any(|s| s["id"] == json!(id)),
        "revoked on Mac B"
    );

    // Without thread control on Mac B every secret frame is refused.
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ControlThreads);
    for (req, frame) in [
        (
            "l-2",
            json!({"type": "list_secrets", "clientRequestId": "l-k2", "machine": remote_machine()}),
        ),
        ("c-2", create("c-k2")),
    ] {
        let res = command(&mut ws, req, frame).await;
        assert_eq!(res["ok"], false, "{req} without thread control: {res}");
    }
    assert!(local_secrets(&mesh.b.host, "b-list-3").await.is_empty());
    mesh.close().await;
}

#[tokio::test]
async fn secrets_without_settings_trust_are_refused() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ManageSettings);
    let res = command(&mut ws, "c-ms", create("c-k-ms")).await;
    assert_eq!(res["ok"], false, "{res}");
    assert!(local_secrets(&mesh.b.host, "b-ms").await.is_empty());
    mesh.close().await;
}

#[tokio::test]
async fn secrets_deny_worker_voter_and_phone_peers() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    for (label, role) in [
        ("worker", PeerRole::Worker),
        ("voter", PeerRole::Voter),
        ("phone", PeerRole::Phone),
    ] {
        mesh.access.set_member_role("node-a", role);
        let res = command(
            &mut ws,
            &format!("l-{label}"),
            json!({"type": "list_secrets", "clientRequestId": format!("l-k-{label}"), "machine": remote_machine()}),
        )
        .await;
        assert_eq!(res["ok"], false, "{label} must be denied: {res}");
    }
    for raw in [
        json!({"type": "list_secrets", "reqId": "r", "clientRequestId": "c", "machine": remote_machine()}),
        json!({"type": "revoke_secret", "reqId": "r", "clientRequestId": "c", "id": "sec_x", "machine": remote_machine()}),
    ] {
        let frame: ClientFrame = serde_json::from_value(raw).unwrap();
        assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
    }
    mesh.close().await;
}

/// A target that does not advertise Secrets answers `remote_outdated` before the value leaves.
#[tokio::test]
async fn secrets_on_peer_without_capability_is_remote_outdated() {
    let a = open_test_host("device-a", "Mac A").await;
    a.host.set_peer_dialer(Arc::new(DropAfterReceiveDialer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app_router = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app_router).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let res = command(&mut ws, "old", create("k1")).await;
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["reason"], "remote_outdated", "{res}");
    a.host.shutdown().await;
    server.abort();
}
