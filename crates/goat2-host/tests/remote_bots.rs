//! Two-host integration tests for Settings > Bots & Channels on another machine over Pen 2
//! (`ui_remote_settings.bots_channels/1`, `PeerRpcBody::UiSettings`): Mac A's window lists, creates,
//! edits, archives and restores Mac B's bots, and every change lands in Mac B's bot store only. Bots need
//! thread-control trust; workers, voters, phones and older peers are refused.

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

const KEPT: &str = "AKIAHUNTER2STAGING77";

async fn command(ws: &mut UiSocket, req_id: &str, mut frame: Value) -> Value {
    frame["reqId"] = json!(req_id);
    send_json(ws, frame).await;
    read_until(ws, |v| {
        v["type"] == "command_result" && v["reqId"] == req_id
    })
    .await
}

async fn local_bots(host: &goat2_host::core::Host) -> Vec<Value> {
    let reply = WsHost::command(
        host,
        serde_json::from_value::<ClientFrame>(json!({
            "type": "list_bots", "reqId": "own", "clientRequestId": format!("own-{}", uuid_like())
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    serde_json::to_value(reply).unwrap()["bots"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn uuid_like() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    format!("{}", N.fetch_add(1, Ordering::Relaxed))
}

fn create(name: &str, key: &str) -> Value {
    json!({"type": "create_bot", "clientRequestId": key, "name": name, "purpose": "Release notes",
        "face": {"shape": "round", "color": "#10A37F", "goat": true},
        "modelSelection": {"instanceId": "codex", "model": "test-model"},
        "machine": remote_machine()})
}

#[tokio::test]
async fn host_status_advertises_remote_bots() {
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
    assert_eq!(frame["remoteBots"], true, "{frame}");
    mesh.close().await;
}

#[tokio::test]
async fn bots_are_created_and_changed_on_the_target_only() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;

    let created = command(&mut ws, "c-1", create("Scribe 4410", "c-k1")).await;
    assert_eq!(created["ok"], true, "{created}");
    let bot_id = created["value"]["botId"]
        .as_str()
        .expect("botId")
        .to_owned();
    // A retry of the same create replays its answer: still one bot on Mac B.
    let again = command(&mut ws, "c-1b", create("Scribe 4410", "c-k1")).await;
    assert_eq!(again["value"]["botId"], json!(bot_id), "{again}");

    let listed = command(
        &mut ws,
        "l-1",
        json!({"type": "list_bots", "clientRequestId": "l-k1", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(listed["ok"], true, "{listed}");
    let names: Vec<&str> = listed["value"]["bots"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["name"].as_str())
        .collect();
    assert_eq!(
        names.iter().filter(|n| **n == "Scribe 4410").count(),
        1,
        "{listed}"
    );

    let renamed = command(
        &mut ws,
        "u-1",
        json!({"type": "update_bot", "clientRequestId": "u-k1", "botId": bot_id,
        "name": "Scribe 4411", "instructions": "Write short notes.", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(renamed["ok"], true, "{renamed}");
    let archived = command(
        &mut ws,
        "a-1",
        json!({"type": "archive_bot", "clientRequestId": "a-k1", "botId": bot_id, "machine": remote_machine()}),
    )
    .await;
    assert_eq!(archived["ok"], true, "{archived}");
    let restored = command(
        &mut ws,
        "r-1",
        json!({"type": "restore_bot", "clientRequestId": "r-k1", "botId": bot_id, "machine": remote_machine()}),
    )
    .await;
    assert_eq!(restored["ok"], true, "{restored}");

    // Mac B's bot store has the renamed bot; Mac A's has none of it.
    let on_b = local_bots(&mesh.b.host).await;
    let bot = on_b
        .iter()
        .find(|b| b["botId"] == json!(bot_id))
        .expect("bot on Mac B");
    assert_eq!(bot["name"], "Scribe 4411");
    assert_eq!(bot["instructions"], "Write short notes.");
    assert!(bot["archivedAt"].is_null(), "{bot}");
    assert!(
        !local_bots(&mesh.a.host)
            .await
            .iter()
            .any(|b| b["botId"] == json!(bot_id)
                || b["name"]
                    .as_str()
                    .is_some_and(|n| n.starts_with("Scribe 441"))),
        "nothing lands on Mac A"
    );

    // Without thread control on Mac B every bot frame is refused.
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ControlThreads);
    for (req, frame) in [
        (
            "l-2",
            json!({"type": "list_bots", "clientRequestId": "l-k2", "machine": remote_machine()}),
        ),
        (
            "u-2",
            json!({"type": "update_bot", "clientRequestId": "u-k2", "botId": bot_id, "name": "Taken", "machine": remote_machine()}),
        ),
        (
            "s-2",
            json!({"type": "slack_channel", "clientRequestId": "s-k2", "request": {"op": "get_settings"}, "machine": remote_machine()}),
        ),
    ] {
        let res = command(&mut ws, req, frame).await;
        assert_eq!(res["ok"], false, "{req} without thread control: {res}");
    }
    let on_b = local_bots(&mesh.b.host).await;
    assert!(on_b.iter().any(|b| b["name"] == "Scribe 4411"));
    mesh.close().await;
}

/// A bot on Mac B whose instructions hold a value kept from other machines shows it hidden at Mac A;
/// saving that view from Mac A would write the mark over the value, so Mac B refuses it. Other fields
/// still change.
#[tokio::test]
async fn a_hidden_value_in_a_bot_is_not_overwritten_from_another_machine() {
    let mesh = Mesh::new().await;
    let created = WsHost::command(
        &mesh.b.host,
        serde_json::from_value::<ClientFrame>(json!({
            "type": "create_bot", "reqId": "seed", "clientRequestId": "seed", "name": "Deployer",
            "purpose": "Deploys", "face": {"shape": "round", "color": "#10A37F", "goat": true},
            "modelSelection": {"instanceId": "codex", "model": "test-model"}
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    let bot_id = serde_json::to_value(&created).unwrap()["botId"]
        .as_str()
        .unwrap()
        .to_owned();
    WsHost::command(
        &mesh.b.host,
        serde_json::from_value::<ClientFrame>(json!({
            "type": "update_bot", "reqId": "seed-2", "clientRequestId": "seed-2", "botId": bot_id,
            "instructions": format!("Use the deploy key {KEPT} for staging.")
        }))
        .unwrap(),
    )
    .await
    .unwrap();
    let mut ws = mesh.connect().await;
    let listed = command(
        &mut ws,
        "l-h",
        json!({"type": "list_bots", "clientRequestId": "l-hk", "machine": remote_machine()}),
    )
    .await;
    let shown = listed["value"]["bots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["botId"] == json!(bot_id))
        .expect("bot")["instructions"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(!shown.contains(KEPT), "{listed}");
    let saved = command(
        &mut ws,
        "u-h",
        json!({"type": "update_bot", "clientRequestId": "u-hk", "botId": bot_id,
        "instructions": format!("{shown} Also post a summary."), "machine": remote_machine()}),
    )
    .await;
    assert_eq!(saved["ok"], false, "{saved}");
    assert_eq!(saved["error"]["reason"], "not_allowed", "{saved}");
    let renamed = command(
        &mut ws,
        "u-n",
        json!({"type": "update_bot", "clientRequestId": "u-nk", "botId": bot_id,
        "name": "Deployer 2", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(renamed["ok"], true, "{renamed}");
    let on_b = local_bots(&mesh.b.host).await;
    let bot = on_b.iter().find(|b| b["botId"] == json!(bot_id)).unwrap();
    assert!(
        bot["instructions"].as_str().unwrap().contains(KEPT),
        "the value stays on Mac B"
    );
    assert_eq!(bot["name"], "Deployer 2");
    mesh.close().await;
}

/// Settings trust is needed too: without it Mac B answers nothing about its bots.
#[tokio::test]
async fn bots_without_settings_trust_are_refused() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ManageSettings);
    let res = command(
        &mut ws,
        "l-ms",
        json!({"type": "list_bots", "clientRequestId": "l-k-ms", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(res["ok"], false, "{res}");
    let res = command(&mut ws, "c-ms", create("Nope", "c-k-ms")).await;
    assert_eq!(res["ok"], false, "{res}");
    assert!(
        !local_bots(&mesh.b.host)
            .await
            .iter()
            .any(|b| b["name"] == "Nope")
    );
    mesh.close().await;
}

#[tokio::test]
async fn bots_deny_worker_voter_and_phone_peers() {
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
            json!({"type": "list_bots", "clientRequestId": format!("l-k-{label}"), "machine": remote_machine()}),
        )
        .await;
        assert_eq!(res["ok"], false, "{label} must be denied: {res}");
    }
    for raw in [
        json!({"type": "list_bots", "reqId": "r", "clientRequestId": "c", "machine": remote_machine()}),
        json!({"type": "archive_bot", "reqId": "r", "clientRequestId": "c", "botId": "bot_x", "machine": remote_machine()}),
        json!({"type": "slack_channel", "reqId": "r", "clientRequestId": "c", "request": {"op": "get_settings"}, "machine": remote_machine()}),
    ] {
        let frame: ClientFrame = serde_json::from_value(raw).unwrap();
        assert_eq!(phone_frame_policy(&frame), PhoneFramePolicy::LocalUiOnly);
    }
    mesh.close().await;
}

/// A target that does not advertise Bots & Channels answers `remote_outdated` before the request leaves.
#[tokio::test]
async fn bots_on_peer_without_capability_is_remote_outdated() {
    let a = open_test_host("device-a", "Mac A").await;
    a.host.set_peer_dialer(Arc::new(DropAfterReceiveDialer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app_router = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app_router).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let res = command(&mut ws, "old", create("Old", "k1")).await;
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["reason"], "remote_outdated", "{res}");
    a.host.shutdown().await;
    server.abort();
}
