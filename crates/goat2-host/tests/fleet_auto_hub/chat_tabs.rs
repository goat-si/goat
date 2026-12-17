//! A secondary desktop's real UI socket and the Hub's authenticated peer router.
use super::remote_settings_support::{CapsDialer, UiSocket, open_test_host, read_until, send_json};
use super::*;

async fn command(ws: &mut UiSocket, frame: Value) -> Value {
    let id = frame["reqId"].clone();
    send_json(ws, frame).await;
    read_until(ws, |v| v["reqId"] == id).await
}

async fn next_revision(observer: &mut UiSocket, previous: u64) -> u64 {
    let status = read_until(observer, |v| {
        v["remoteBotRevision"]
            .as_u64()
            .is_some_and(|n| n > previous)
    })
    .await;
    status["remoteBotRevision"].as_u64().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn secondary_chat_tabs_follow_the_applied_hub() {
    let a = Desktop::upgrade(A).await;
    let b = Desktop::upgrade(B).await;
    let (mut first, mut second) = pen::pair(&a, &b).await;
    let owner = assert_projection(&a, &b, B).await;
    let hub = b.host.this_machine().unwrap();
    let main = &b.main.bot_id;
    let before = a.host.bot(main);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=test", listener.local_addr().unwrap());
    let router = goat2_host::ws::router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let tab = |id: &str, action: Value| {
        json!({
            "type":"bot_chat_tab", "reqId":id, "clientRequestId":id,
            "botId":main, "action":action, "machine":hub,
            "expectedPoolOwner":{"nodeId":owner.node_id,"generation":owner.generation.to_string(),
            "rosterRevision":owner.roster_revision.to_string(),"clusterId":owner.cluster_id}
        })
    };
    let open = |id| tab(id, json!({"op":"open"}));
    let decoded: ClientFrame = serde_json::from_value(open("open")).unwrap();
    use goat2_host::ws::phone::{PhoneFramePolicy, phone_frame_policy};
    assert_eq!(phone_frame_policy(&decoded), PhoneFramePolicy::LocalUiOnly);
    let mut missing = open("missing");
    missing.as_object_mut().unwrap().remove("expectedPoolOwner");
    assert_eq!(
        command(&mut ws, missing).await["error"]["reason"],
        "not_authorized"
    );
    let mut stale = open("stale");
    stale["expectedPoolOwner"]["generation"] = json!((owner.generation + 1).to_string());
    assert_eq!(command(&mut ws, stale.clone()).await["ok"], false);
    let err = a
        .host
        .remote_settings_rpc(&hub, serde_json::from_value(stale).unwrap())
        .await
        .unwrap_err();
    assert_eq!(err.reason, "not_authorized");
    let mut unmapped = open("unmapped");
    unmapped["botId"] = json!("not-mapped");
    assert_eq!(command(&mut ws, unmapped).await["ok"], false);
    second
        .access
        .set_member_role(first.access.self_id(), PeerRole::Worker);
    assert!(a.host.remote_settings_rpc(&hub, decoded).await.is_err());
    second
        .access
        .set_member_role(first.access.self_id(), PeerRole::Peer);
    assert!(b.host.bot(main).unwrap().chat_tabs.is_empty());

    // A second window sees profile changes independently of the editing window's replies.
    let mut observer = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    send_json(
        &mut observer,
        json!({"type":"subscribe_cards","subId":"cards","includeRemote":true}),
    )
    .await;
    let interest = command(
        &mut observer,
        json!({
            "type":"set_machine_interest","reqId":"visible","clientRequestId":"visible",
            "machine":hub,"level":"visible"
        }),
    )
    .await;
    assert_eq!(interest["ok"], true, "{interest}");
    let cards = a.host.remote_cards().unwrap();
    wait("secondary synced the Hub cards", || {
        cards.answer_one(B).is_some_and(|m| m.synced)
    })
    .await;
    send_json(
        &mut observer,
        json!({"type":"subscribe_host_status","subId":"status"}),
    )
    .await;
    let status = read_until(&mut observer, |v| v["type"] == "host_status").await;
    let revision = status["remoteBotRevision"].as_u64().unwrap();

    let opened = command(&mut ws, open("open")).await;
    assert_eq!(opened["ok"], true, "{opened}");
    let id = opened["value"]["threadId"].as_str().unwrap();
    let thread = goat2_contracts::ThreadId::new(id);
    let revision = next_revision(&mut observer, revision).await;
    for (sub, target) in [
        ("new", id),
        ("main", b.main.session_thread_id.as_str()),
        ("back", id),
    ] {
        send_json(
            &mut ws,
            json!({"type":"subscribe_thread","subId":sub,"threadId":target,"machine":hub}),
        )
        .await;
        let caught = read_until(&mut ws, |v| {
            v["subId"] == sub && (v["type"] == "error" || v["type"] == "thread_caught_up")
        })
        .await;
        assert_eq!(caught["type"], "thread_caught_up", "{caught}");
        send_json(&mut ws, json!({"type":"unsubscribe","subId":sub})).await;
    }
    assert_eq!(
        command(&mut ws, open("open")).await["value"]["threadId"],
        id
    );
    let roster = || async {
        a.list_on(&b)
            .await
            .into_iter()
            .find(|bot| &bot.bot_id == main)
            .unwrap()
    };
    let profile = roster().await;
    assert_eq!(profile.chat_tabs.len(), 1);
    assert_eq!(profile.chat_tabs[0].thread_id, thread);
    let renamed = command(
        &mut ws,
        json!({
            "type":"rename_thread", "reqId":"rename", "clientRequestId":"rename",
            "threadId":id, "machine":hub, "title":"Release review"
        }),
    )
    .await;
    assert_eq!(renamed["ok"], true, "{renamed}");
    assert_eq!(
        b.host.store().card(&thread).unwrap().title,
        "Release review"
    );
    let close = tab("close", json!({"op":"close","threadId":id}));
    assert_eq!(command(&mut ws, close).await["ok"], true);
    // Close and reopen only change the profile. A card-only refresh would miss them.
    let revision = next_revision(&mut observer, revision).await;
    assert!(roster().await.chat_tabs[0].closed_at.is_some());
    let reopened = command(&mut ws, tab("reopen", json!({"op":"reopen"}))).await;
    assert_eq!(reopened["value"]["threadId"], id, "{reopened}");
    next_revision(&mut observer, revision).await;
    assert!(roster().await.chat_tabs[0].closed_at.is_none());
    // Hold the Hub lifecycle lock until the authorized command is queued behind us.
    // The waiting command holds another reference while acquiring this bot’s mutex.
    use goat2_host_core::bot::commands::lock_bot_lifecycle;
    // Use this fixture's unique member, since all main bots share a lock key.
    let member = &b.planner.as_ref().unwrap().bot_id;
    let hold = lock_bot_lifecycle(member).await;
    let lock = tokio::sync::OwnedMutexGuard::mutex(&hold).clone();
    let count = Arc::strong_count(&lock);
    let mut edit = open("queued");
    edit["botId"] = json!(member);
    let queued = command(&mut ws, edit);
    let downgrade = async {
        wait("Hub chat waiting for the lifecycle lock", || {
            Arc::strong_count(&lock) > count
        })
        .await;
        second
            .access
            .set_member_role(first.access.self_id(), PeerRole::Worker);
        drop(hold);
    };
    let (answer, ()) = tokio::join!(queued, downgrade);
    assert_eq!(answer["ok"], false, "{answer}");
    assert!(answer.get("value").is_none());
    drop(lock_bot_lifecycle(member).await);
    assert!(b.host.bot(member).unwrap().chat_tabs.is_empty());
    second
        .access
        .set_member_role(first.access.self_id(), PeerRole::Peer);
    second.access.revoke_member(first.access.self_id());
    assert_eq!(command(&mut ws, open("revoked")).await["ok"], false);
    assert_eq!(b.host.bot(main).unwrap().chat_tabs.len(), 1);
    assert_eq!(a.host.bot(main), before);
    assert!(a.host.store().card(&thread).is_none());
    first.assert_running();
    second.assert_running();
    drop(observer);
    drop(ws);
    server.abort();
    tokio::join!(a.host.shutdown(), b.host.shutdown());
}

#[tokio::test]
async fn older_hub_with_remote_bots_cannot_receive_chat_tabs() {
    use goat2_host_peer::peer::{
        MESH_CAP_REMOTE_DISPATCH, MESH_CAP_UI_REMOTE_BOTS, MESH_CAP_UI_REMOTE_SETTINGS,
    };
    let a = open_test_host("device-a", "A").await;
    a.host.set_peer_dialer(Arc::new(CapsDialer(vec![
        MESH_CAP_REMOTE_DISPATCH,
        MESH_CAP_UI_REMOTE_SETTINGS,
        MESH_CAP_UI_REMOTE_BOTS,
    ])));
    let hub = MachineRef {
        node_id: "device-b".into(),
        name: "Hub".into(),
    };
    let frame = serde_json::from_value(json!({
        "type":"bot_chat_tab", "reqId":"r", "clientRequestId":"c",
        "botId":"goat", "machine":hub, "action":{"op":"open"},
        "expectedPoolOwner":{"nodeId":"device-b","generation":"1","rosterRevision":"1","clusterId":"pool"}
    })).unwrap();
    let err = a.host.remote_settings_rpc(&hub, frame).await.unwrap_err();
    assert_eq!(err.reason, "remote_outdated", "{err:?}");
    a.host.shutdown().await;
}
