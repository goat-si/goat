//! Secondary WebSocket to a real Hub, including the peer settings decoder.
use super::remote_settings_support::{UiSocket, read_until, send_json};
use super::*;
use goat2_host::ws::phone::{PhoneFramePolicy, phone_frame_policy};
use goat2_host_ports::core::bot_reset_fence::current_epoch;

async fn command(ws: &mut UiSocket, frame: Value) -> Value {
    let id = frame["reqId"].clone();
    send_json(ws, frame).await;
    read_until(ws, |v| v["reqId"] == id).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn secondary_bot_settings_follow_the_applied_hub() {
    let a = Desktop::upgrade(A).await;
    let b = Desktop::upgrade(B).await;
    let (mut first, mut second) = pen::pair(&a, &b).await;
    let owner = assert_projection(&a, &b, B).await;
    let hub = b.host.this_machine().unwrap();
    let bot = &b.planner.as_ref().unwrap().bot_id;
    let epoch = || current_epoch(b.dir.path(), bot.as_str());
    let path = format!("memory/bots/{bot}/MEMORY.md");
    let note = b.dir.path().join(&path);
    std::fs::create_dir_all(note.parent().unwrap()).unwrap();
    std::fs::write(&note, "Planner notes").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=test", listener.local_addr().unwrap());
    let router = goat2_host::ws::router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let channels = |id: &str| {
        json!({
            "type":"bot_channel","reqId":id,"clientRequestId":id,
            "machine":hub,"request":{"op":"list_connections","platform":"discord"}
        })
    };
    let result = command(&mut ws, channels("channels")).await;
    assert_eq!(
        result["value"]["botChannel"]["kind"], "connections",
        "{result}"
    );
    let reset = |id: &str| {
        json!({
            "type":"reset_bot_memory","reqId":id,"clientRequestId":id,"botId":bot,"machine":hub,
            "expectedPoolOwner":{"nodeId":owner.node_id,"generation":owner.generation.to_string(),
            "rosterRevision":owner.roster_revision.to_string(),"clusterId":owner.cluster_id}
        })
    };
    let decode = |v| serde_json::from_value::<ClientFrame>(v).unwrap();
    assert_eq!(
        phone_frame_policy(&decode(reset("phone"))),
        PhoneFramePolicy::LocalUiOnly
    );
    let mut missing = reset("missing");
    missing.as_object_mut().unwrap().remove("expectedPoolOwner");
    assert_eq!(command(&mut ws, missing).await["ok"], false);
    let mut unscoped = reset("unscoped");
    unscoped.as_object_mut().unwrap().remove("machine");
    assert_eq!(command(&mut ws, unscoped).await["ok"], false);
    let mut target = reset("target");
    target["machine"] = json!(a.host.this_machine().unwrap());
    assert_eq!(command(&mut ws, target).await["ok"], false);
    let mut stale = reset("stale");
    stale["expectedPoolOwner"]["generation"] = json!((owner.generation + 1).to_string());
    let mut unmapped = reset("unmapped");
    unmapped["botId"] = json!("unknown");
    let mut revision = reset("revision");
    revision["expectedPoolOwner"]["rosterRevision"] =
        json!((owner.roster_revision + 1).to_string());
    let mut wrong_hub = reset("wrong-hub");
    wrong_hub["expectedPoolOwner"]["nodeId"] = json!(A);
    for frame in [stale, revision, wrong_hub, unmapped] {
        assert_eq!(command(&mut ws, frame.clone()).await["ok"], false);
        let err = a
            .host
            .remote_settings_rpc(&hub, decode(frame))
            .await
            .unwrap_err();
        assert_eq!(err.reason, "not_authorized");
    }
    let peer = first.access.self_id();
    second.access.set_member_role(peer, PeerRole::Worker);
    assert_eq!(command(&mut ws, channels("denied")).await["ok"], false);
    assert_eq!(command(&mut ws, reset("worker")).await["ok"], false);
    second.access.set_member_role(peer, PeerRole::Peer);
    assert_eq!(epoch(), 0);

    assert_eq!(std::fs::read_to_string(&note).unwrap(), "Planner notes");
    let done = command(&mut ws, reset("confirmed")).await;
    assert_eq!(
        done["value"]["botMemoryReset"]["botId"],
        json!(bot),
        "{done}"
    );
    assert!(!note.exists());
    std::fs::create_dir_all(note.parent().unwrap()).unwrap();
    std::fs::write(&note, "After confirmation").unwrap();
    assert_eq!(command(&mut ws, reset("confirmed")).await["ok"], true);
    assert_eq!(epoch(), 1);

    // Revoke after admission, while the command is waiting on the selected bot.
    use goat2_host_core::bot::commands::lock_bot_lifecycle;
    let hold = lock_bot_lifecycle(bot).await;
    let lock = tokio::sync::OwnedMutexGuard::mutex(&hold).clone();
    let count = Arc::strong_count(&lock);
    let revoke = async {
        wait("reset queued for the bot lock", || {
            Arc::strong_count(&lock) > count
        })
        .await;
        second.access.revoke_member(peer);
        drop(hold);
    };
    let (reply, ()) = tokio::join!(command(&mut ws, reset("queued")), revoke);
    assert_eq!(reply["ok"], false, "{reply}");
    drop(lock_bot_lifecycle(bot).await);
    assert_eq!(command(&mut ws, reset("confirmed")).await["ok"], false);
    assert_eq!(epoch(), 1);
    assert_eq!(current_epoch(a.dir.path(), bot.as_str()), 0);
    assert_eq!(current_epoch(b.dir.path(), b.main.bot_id.as_str()), 0);
    assert_eq!(
        std::fs::read_to_string(&note).unwrap(),
        "After confirmation"
    );
    first.assert_running();
    second.assert_running();
    drop(ws);
    server.abort();
    tokio::join!(a.host.shutdown(), b.host.shutdown());
}

#[tokio::test]
async fn older_bots_peer_cannot_receive_resets_or_channel_writes() {
    use super::remote_settings_support::{CapsDialer, open_test_host};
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
        "type":"reset_bot_memory", "reqId":"r", "clientRequestId":"c",
        "botId":"goat", "machine":hub,
        "expectedPoolOwner":{"nodeId":"device-b","generation":"1","rosterRevision":"1","clusterId":"pool"}
    })).unwrap();
    let err = a.host.remote_settings_rpc(&hub, frame).await.unwrap_err();
    assert_eq!(err.reason, "remote_outdated", "{err:?}");
    let unlink = serde_json::from_value(json!({
        "type":"bot_channel", "reqId":"unlink", "clientRequestId":"unlink-key", "machine":hub,
        "request":{"op":"unlink_user","platform":"discord","connectionId":"test","externalUserId":"user"}
    })).unwrap();
    let err = a.host.remote_settings_rpc(&hub, unlink).await.unwrap_err();
    assert_eq!(err.reason, "remote_outdated", "{err:?}");
    // The same peer still receives compatible reads. CapsDialer drops after receiving one.
    let list = serde_json::from_value(json!({
        "type":"bot_channel", "reqId":"list", "clientRequestId":"list-key", "machine":hub,
        "request":{"op":"list_connections"}
    }))
    .unwrap();
    let err = a.host.remote_settings_rpc(&hub, list).await.unwrap_err();
    assert_eq!(err.reason, "remote_unreachable", "{err:?}");
    a.host.shutdown().await;
}
