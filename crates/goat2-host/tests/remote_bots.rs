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
    assert_eq!(frame["executionMachineDefaults"], true, "{frame}");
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
        "name": "Scribe 4411", "instructions": "Write short notes.", "defaultWorkMachineId": "desk-b", "machine": remote_machine()}),
    )
    .await;
    assert_eq!(renamed["ok"], true, "{renamed}");
    assert_eq!(renamed["value"]["bot"]["defaultWorkMachineId"], "desk-b");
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

fn main_bot(bots: &[Value]) -> Value {
    bots.iter()
        .find(|b| b["role"] == "main" && b["archivedAt"].is_null())
        .cloned()
        .expect("main bot")
}

fn model_change(req: &str, bot_id: &Value, model: &str) -> Value {
    json!({"type": "update_bot", "clientRequestId": format!("{req}-k"), "botId": bot_id,
        "defaultModelSelection": {"instanceId": "codex", "model": model}, "machine": remote_machine()})
}

/// The bot chat's model picker on a secondary (Mac A) changes the synced main bot that answers on the Hub (Mac B):
/// update_bot naming Mac B changes Mac B's main bot and moves its session thread to that model, the answer carries the
/// bot Mac B saved, and Mac A's own main bot (the same id on every machine) keeps its model.
#[tokio::test]
async fn a_remote_main_bot_model_changes_on_its_machine_only() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    let hub_main = main_bot(&local_bots(&mesh.b.host).await);
    let own_main = main_bot(&local_bots(&mesh.a.host).await);
    assert_eq!(
        hub_main["botId"], own_main["botId"],
        "both machines name their main bot alike"
    );
    let session = goat2_contracts::ThreadId::new(
        hub_main["sessionThreadId"]
            .as_str()
            .expect("session thread"),
    );

    let changed = command(
        &mut ws,
        "m-1",
        model_change("m-1", &hub_main["botId"], "test-model-2"),
    )
    .await;
    assert_eq!(changed["ok"], true, "{changed}");
    assert_eq!(
        changed["value"]["bot"]["botId"], hub_main["botId"],
        "{changed}"
    );
    assert_eq!(
        changed["value"]["bot"]["defaultModelSelection"]["model"], "test-model-2",
        "{changed}"
    );

    let on_b = main_bot(&local_bots(&mesh.b.host).await);
    assert_eq!(
        on_b["defaultModelSelection"]["model"], "test-model-2",
        "{on_b}"
    );
    let card = mesh
        .b
        .host
        .store()
        .card(&session)
        .expect("hub session card");
    assert_eq!(
        card.engine.model_selection.model, "test-model-2",
        "the Hub's bot thread runs the new model"
    );
    assert_eq!(
        main_bot(&local_bots(&mesh.a.host).await)["defaultModelSelection"],
        own_main["defaultModelSelection"],
        "Mac A's same-id main bot keeps its model"
    );
    mesh.close().await;
}

/// The Hub offline: the model change is refused with remote_unreachable naming it, and neither machine's bot changes.
#[tokio::test]
async fn a_remote_bot_model_change_to_an_offline_machine_is_refused() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    let hub_main = main_bot(&local_bots(&mesh.b.host).await);
    let own_main = main_bot(&local_bots(&mesh.a.host).await);
    mesh.dialer
        .online
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let res = command(
        &mut ws,
        "m-off",
        model_change("m-off", &hub_main["botId"], "test-model-2"),
    )
    .await;
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["reason"], "remote_unreachable", "{res}");
    assert!(
        res["error"]["message"].as_str().unwrap().contains("Mac B"),
        "{res}"
    );
    assert_eq!(
        main_bot(&local_bots(&mesh.b.host).await)["defaultModelSelection"],
        hub_main["defaultModelSelection"]
    );
    assert_eq!(
        main_bot(&local_bots(&mesh.a.host).await)["defaultModelSelection"],
        own_main["defaultModelSelection"]
    );
    mesh.close().await;
}

/// A Hub on an older GOAT 2 (no Bots & Channels capability) is refused with remote_outdated before the change leaves,
/// and this host never applies it to its own same-id bot.
#[tokio::test]
async fn a_remote_bot_model_change_to_an_older_machine_is_remote_outdated() {
    let a = open_test_host("device-a", "Mac A").await;
    a.host.set_peer_dialer(Arc::new(DropAfterReceiveDialer));
    let own_main = main_bot(&local_bots(&a.host).await);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app_router = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app_router).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let res = command(
        &mut ws,
        "m-old",
        model_change("m-old", &own_main["botId"], "test-model-2"),
    )
    .await;
    assert_eq!(res["ok"], false, "{res}");
    assert_eq!(res["error"]["reason"], "remote_outdated", "{res}");
    assert_eq!(
        main_bot(&local_bots(&a.host).await)["defaultModelSelection"],
        own_main["defaultModelSelection"]
    );
    a.host.shutdown().await;
    server.abort();
}

/// A caller bypassing the secondary UI still needs both grants at the receiving peer.
#[tokio::test]
async fn bot_settings_require_both_peer_capabilities() {
    use goat2_host::ws::peer::{Peer, PeerAccess};
    use goat2_host_peer::rpc::{PeerRpcBody, PeerRpcRequest};
    let hub = open_test_host("device-b", "Hub").await;
    let peer = Peer {
        node_id: "node-a".into(),
        name: "Secondary".into(),
    };
    for capability in [
        PeerCapability::ControlThreads,
        PeerCapability::ManageSettings,
    ] {
        let access = PeerAccess::new("node-b");
        access.set_members(
            [peer.node_id.clone(), "node-b".into()]
                .into_iter()
                .collect(),
        );
        access.deny_capability_for_test(&peer.node_id, capability);
        for raw in [
            json!({"type":"reset_bot_memory", "reqId":"reset", "clientRequestId":"reset-key",
                "botId":"goat",
                "expectedPoolOwner":{"nodeId":"device-b","generation":"1","rosterRevision":"1","clusterId":"pool"}}),
            json!({"type":"bot_channel", "reqId":"channels", "clientRequestId":"channel-key",
                "request":{"op":"list_connections"}}),
        ] {
            let request = PeerRpcRequest {
                req_id: "r".into(),
                brain_fence: None,
                body: PeerRpcBody::UiSettings {
                    frame: serde_json::from_value(raw).unwrap(),
                },
            };
            let reply = hub
                .host
                .handle_peer_rpc_with_access(&peer, request, &access)
                .await;
            assert!(!reply.ok);
            assert_eq!(reply.error.unwrap().reason, "not_allowed");
        }
    }
    hub.host.shutdown().await;
}

#[tokio::test]
async fn queued_unlink_rechecks_channel_access_before_changing_policy() {
    use goat2_host::ws::peer::Peer;
    use goat2_host_peer::rpc::{PeerRpcBody, PeerRpcRequest};
    let mesh = Mesh::with_b_options(|options| {
        options.slack_runtime = Some(Arc::new(goat2_host_slack::SlackDispatch));
    })
    .await;
    let host = &mesh.b.host;
    let peer = Peer {
        node_id: "node-a".into(),
        name: "Secondary".into(),
    };
    let memory = host.memory_service();
    let before = memory.policy_generation();
    let hold = memory.send_fence_read().await;
    let request = PeerRpcRequest {
        req_id: "unlink".into(), brain_fence: None,
        body: PeerRpcBody::UiSettings {
            frame: serde_json::from_value(json!({
                "type":"bot_channel", "reqId":"unlink", "clientRequestId":"unlink-key",
                "request":{"op":"unlink_user","platform":"discord","connectionId":"test","externalUserId":"user"}
            })).unwrap(),
        },
    };
    let revoke = async {
        // Tokio queues new readers behind the unlink writer. Refuse to release before it is waiting.
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while memory.try_send_fence_read().is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("unlink reached the memory fence");
        mesh.access.revoke_member("node-a");
        drop(hold);
    };
    let (reply, ()) = tokio::join!(
        host.handle_peer_rpc_with_access(&peer, request, &mesh.access),
        revoke
    );
    assert_eq!(memory.policy_generation(), before);
    let result: Result<Value, goat2_contracts::CommandError> =
        serde_json::from_value(reply.value.unwrap()).unwrap();
    assert_eq!(result.unwrap_err().reason, "not_allowed");
    mesh.close().await;
}
