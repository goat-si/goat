//! The shared harness names the viewer Mac A and the board owner Mac B.
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{BoardId, BoardTrustPartition, ThreadId};
use goat2_host::api::WsHost;
use goat2_host::mcp::remote_dispatch::{OpenedPeerStream, PeerDialer, RemoteDialError};
use goat2_host::ws::peer::{PEER_PANEL_STREAM_PATH, PeerRole, peer_io};
use goat2_host_ports::board::{BoardCaller, BoardEffectiveWakePolicy, BoardService};
use goat2_host_testkit as _;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message;

mod remote_settings_support;
use remote_settings_support::*;

async fn create(mesh: &Mesh) -> (ThreadId, BoardId) {
    let host = &mesh.b.host;
    let owner = host
        .command(
            serde_json::from_value(json!({
                "type":"start_thread", "reqId":"owner", "clientRequestId":"owner", "kind":"user",
                "title":"owner", "modelSelection":{"instanceId":"codex","model":"m"}
            }))
            .unwrap(),
        )
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.board()
        .create_board(
            owner.clone(),
            BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::Always,
        )
        .await
        .unwrap();
    let board = BoardId::for_owner(&owner);
    (owner, board)
}

fn subscribe(board: &BoardId) -> Value {
    json!({"type":"subscribe_board","boardId":board,"machine":remote_machine(),"reqId":"s"})
}

fn action(id: &str, action: Value) -> Value {
    json!({"type":"board_action","reqId":id,"clientRequestId":id,"action":action,"machine":remote_machine()})
}

async fn ask(ws: &mut UiSocket, frame: Value) -> Value {
    let id = frame["reqId"].clone();
    send_json(ws, frame).await;
    read_until(ws, |v| v["type"] == "command_result" && v["reqId"] == id).await
}

#[tokio::test]
async fn viewer_advertises_remote_board() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    send_json(&mut ws, json!({"type":"subscribe_host_status","subId":"h"})).await;
    let status = read_until(&mut ws, |v| v["type"] == "host_status").await;
    assert_eq!(status["remoteBoard"], true);
    mesh.close().await;
}

#[tokio::test]
async fn live_board_and_actions_on_owner_release_on_unsubscribe() {
    let mesh = Mesh::new().await;
    let (owner, board) = create(&mesh).await;
    let runtime = mesh.b.host.board();
    let baseline = runtime.effects().listener_count();
    let mut ws = mesh.connect().await;
    let answer = ask(&mut ws, subscribe(&board)).await;
    assert!(
        answer["value"]["boardSubscription"]["summary"].is_object(),
        "{answer}"
    );
    assert_eq!(runtime.effects().listener_count(), baseline + 1);
    let input = serde_json::from_value(json!({
        "boardId": board, "kind":"progress", "text":"agent progress", "clientRequestId":"agent"
    }))
    .unwrap();
    let post = runtime
        .service()
        .post(&BoardCaller::personal_thread(owner), input)
        .await
        .unwrap();
    let event = read_until(&mut ws, |v| {
        v["type"] == "board_update" && v["update"]["event"]["seq"] == post.event.seq
    })
    .await;
    assert_eq!(event["machine"], remote_machine());
    assert_eq!(event["boardId"], json!(board));
    let request = action(
        "post",
        json!({"action":"post","input":{
            "boardId":board, "kind":"instruction", "text":"person instruction", "clientRequestId":"person"
        }}),
    );
    let answer = ask(&mut ws, request).await;
    assert_eq!(
        answer["value"]["boardAction"]["result"]["event"]["author"]["kind"], "person",
        "{answer}"
    );
    let page = runtime
        .service()
        .read(
            &BoardCaller::Person,
            serde_json::from_value(json!({"boardId":board})).unwrap(),
        )
        .await
        .unwrap();
    assert!(
        serde_json::to_string(&page)
            .unwrap()
            .contains("person instruction")
    );
    for request in [
        json!({"action":"summary","boardId":board}),
        json!({"action":"read","input":{"boardId":board}}),
        json!({"action":"plan_read","input":{"boardId":board}}),
    ] {
        let kind = request["action"].as_str().unwrap();
        let answer = ask(&mut ws, action(kind, request.clone())).await;
        assert_eq!(answer["value"]["boardAction"]["action"], kind, "{answer}");
    }
    let answer = ask(
        &mut ws,
        json!({"type":"unsubscribe_board","reqId":"u","boardId":board,"machine":remote_machine()}),
    )
    .await;
    assert_eq!(answer["ok"], true, "{answer}");
    tokio::time::timeout(Duration::from_secs(5), async {
        while runtime.effects().listener_count() != baseline {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("owner released its per-stream board hub");
    mesh.close().await;
}

#[tokio::test]
async fn offline_old_peer_and_roles_fail_closed() {
    let mesh = Mesh::new().await;
    let (_, board) = create(&mesh).await;
    let mut ws = mesh.connect().await;
    for role in [PeerRole::Voter, PeerRole::Worker] {
        mesh.access.set_member_role("node-a", role);
        let answer = ask(&mut ws, subscribe(&board)).await;
        assert_eq!(answer["ok"], false, "{answer}");
    }
    mesh.dialer.online.store(false, Ordering::SeqCst);
    let answer = ask(&mut ws, subscribe(&board)).await;
    assert_eq!(answer["error"]["reason"], "not_available", "{answer}");
    let answer = ask(
        &mut ws,
        json!({"type":"unsubscribe_board","reqId":"u","boardId":board,"machine":remote_machine()}),
    )
    .await;
    assert_eq!(answer["ok"], true);
    mesh.a
        .host
        .set_peer_dialer(Arc::new(CapsDialer(vec!["cards"])));
    let answer = ask(&mut ws, subscribe(&board)).await;
    assert_eq!(answer["error"]["reason"], "remote_outdated", "{answer}");
    mesh.close().await;
}

#[tokio::test]
async fn peer_cannot_forward_a_second_hop() {
    let mesh = Mesh::new().await;
    let (_, board) = create(&mesh).await;
    let stream = mesh
        .dialer
        .open_rpc_stream("device-b")
        .await
        .unwrap()
        .stream;
    let (mut ws, _) =
        tokio_tungstenite::client_async(format!("ws://goat2{PEER_PANEL_STREAM_PATH}"), stream)
            .await
            .unwrap();
    let hello = ws.next().await.unwrap().unwrap();
    assert!(hello.to_text().unwrap().contains("mesh_hello"));
    ws.send(Message::text(subscribe(&board).to_string()))
        .await
        .unwrap();
    let answer: Value =
        serde_json::from_str(ws.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(answer["reqId"], "s", "{answer}");
    assert_eq!(answer["error"]["reason"], "not_allowed", "{answer}");
    mesh.close().await;
}

// After the subscribe succeeded, sever the real stream on the next request byte.
struct CutWire {
    dialer: Arc<LoopbackDialer>,
    cut: Arc<AtomicBool>,
}
#[async_trait::async_trait]
impl PeerDialer for CutWire {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let mut peer = self.dialer.open_rpc_stream(host).await?;
        let (client, mut wire) = tokio::io::duplex(65536);
        let (mut read, mut write) = tokio::io::split(peer.stream);
        let cut = self.cut.clone();
        tokio::spawn(async move {
            let (mut incoming, mut outgoing) = tokio::io::split(&mut wire);
            let mut buf = [0; 4096];
            tokio::select! {
                _ = tokio::io::copy(&mut read, &mut outgoing) => {},
                () = async {
                    while let Ok(n) = incoming.read(&mut buf).await {
                        if n == 0 || cut.load(Ordering::SeqCst) || write.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                } => {}
            }
        });
        peer.stream = peer_io(vec![], client);
        Ok(peer)
    }
}
#[tokio::test]
async fn link_loss_answers_pending_and_resyncs_then_redials() {
    let mesh = Mesh::new().await;
    let (_, board) = create(&mesh).await;
    let cut = Arc::new(AtomicBool::new(false));
    mesh.a.host.set_peer_dialer(Arc::new(CutWire {
        dialer: mesh.dialer.clone(),
        cut: cut.clone(),
    }));
    let mut ws = mesh.connect().await;
    let sub = ask(&mut ws, subscribe(&board)).await;
    assert_eq!(sub["ok"], true, "{sub}");
    cut.store(true, Ordering::SeqCst);
    send_json(
        &mut ws,
        action("lost", json!({"action":"summary","boardId":board})),
    )
    .await;
    let mut replied = false;
    let mut reset = false;
    while !replied || !reset {
        let frame = read_until(&mut ws, |v| {
            v["reqId"] == "lost" || v["update"]["type"] == "resync"
        })
        .await;
        if frame["reqId"] == "lost" {
            assert!(!replied);
            assert_eq!(frame["error"]["reason"], "not_available");
            assert!(
                frame["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("Mac B")
            );
            replied = true;
        } else {
            assert!(!reset);
            assert_eq!(frame["boardId"], json!(board));
            assert_eq!(frame["machine"], remote_machine());
            assert_eq!(frame["update"]["error"]["code"], "cursor_expired");
            reset = true;
        }
    }
    cut.store(false, Ordering::SeqCst);
    assert_eq!(ask(&mut ws, subscribe(&board)).await["ok"], true);
    mesh.close().await;
}

#[tokio::test]
async fn control_revocation_ends_a_live_watch() {
    use goat2_host::ws::peer::PeerCapability;
    let mesh = Mesh::new().await;
    let (_, board) = create(&mesh).await;
    let mut ws = mesh.connect().await;
    let answer = ask(&mut ws, subscribe(&board)).await;
    assert_eq!(answer["ok"], true, "{answer}");
    mesh.access
        .deny_capability_for_test("node-a", PeerCapability::ControlThreads);
    let reset = read_until(&mut ws, |v| v["update"]["type"] == "resync").await;
    assert_eq!(reset["machine"], remote_machine());
    let denied = ask(&mut ws, subscribe(&board)).await;
    assert_eq!(denied["error"]["reason"], "not_allowed", "{denied}");
    mesh.close().await;
}

#[test]
fn phone_uses_remote_thread_scopes() {
    use goat2_host::ws::phone::{PhoneFramePolicy, phone_frame_policy};
    let board = BoardId::for_owner(&ThreadId::new("thr_owner"));
    for (frame, scope) in [
        (subscribe(&board), "orchestration:read"),
        (
            action("summary", json!({"action":"summary","boardId":board})),
            "orchestration:read",
        ),
        (
            action(
                "post",
                json!({"action":"post","input":{"boardId":board,"kind":"instruction","text":"hello","clientRequestId":"k"}}),
            ),
            "orchestration:operate",
        ),
    ] {
        assert_eq!(
            phone_frame_policy(&serde_json::from_value(frame).unwrap()),
            PhoneFramePolicy::Scope(scope)
        );
    }
}

#[tokio::test]
async fn explicit_self_stays_local_and_shares_the_watch_limit() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    let here = json!({"nodeId":"device-a","name":"Mac A"});
    for i in 0..goat2_contracts::BOARD_WS_MAX_SUBSCRIPTIONS {
        let board = BoardId::for_owner(&ThreadId::new(format!("thr_local_{i}")));
        let mut frame = subscribe(&board);
        frame["machine"] = here.clone();
        let answer = ask(&mut ws, frame).await;
        assert_eq!(answer["ok"], true, "{answer}");
    }
    let board = BoardId::for_owner(&ThreadId::new("thr_remote"));
    let refusal = ask(&mut ws, subscribe(&board)).await;
    assert_eq!(refusal["error"]["reason"], "rate_limited", "{refusal}");
    mesh.close().await;
}

// Keep four actions pending without relying on scheduling or the speed of an owner read.
struct HeldDial {
    dialer: Arc<LoopbackDialer>,
    release: tokio::sync::Notify,
    opens: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl PeerDialer for HeldDial {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        self.release.notified().await;
        self.dialer.open_rpc_stream(host).await
    }
}

#[tokio::test]
async fn concurrent_actions_share_one_dial_and_the_local_action_budget() {
    let mesh = Mesh::new().await;
    let (_, board) = create(&mesh).await;
    let dialer = Arc::new(HeldDial {
        dialer: mesh.dialer.clone(),
        release: tokio::sync::Notify::new(),
        opens: std::sync::atomic::AtomicUsize::new(0),
    });
    mesh.a.host.set_peer_dialer(dialer.clone());
    let mut ws = mesh.connect().await;
    let summary = |id| action(id, json!({"action":"summary","boardId":board}));
    let mut expected = std::collections::HashSet::from(["1", "2", "3", "4"]);
    for id in &expected {
        send_json(&mut ws, summary(*id)).await;
    }
    let mut local = summary("local");
    local.as_object_mut().unwrap().remove("machine");
    for frame in [local, summary("fifth")] {
        let answer = ask(&mut ws, frame).await;
        assert_eq!(answer["error"]["reason"], "busy", "{answer}");
    }
    dialer.release.notify_one();
    while !expected.is_empty() {
        let frame = read_until(&mut ws, |v| v["type"] == "command_result").await;
        assert!(expected.remove(frame["reqId"].as_str().unwrap()));
        assert_eq!(frame["ok"], true, "{frame}");
    }
    assert_eq!(dialer.opens.load(Ordering::SeqCst), 1);
    mesh.close().await;
}
