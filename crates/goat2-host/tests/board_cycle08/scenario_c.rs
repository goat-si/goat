//! Real socket subscription and cursor replay at a CI-sized scale.
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{BoardId, BoardPostInput, BoardTrustPartition, ClientFrame, ThreadId};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::router;
use goat2_host_ports::board::{BoardCaller, BoardEffectiveWakePolicy, BoardService};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn next_text(ws: &mut Socket) -> Value {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let message = ws
                .next()
                .await
                .expect("socket closed")
                .expect("socket error");
            if let Message::Text(text) = message {
                return serde_json::from_str(&text).unwrap();
            }
        }
    })
    .await
    .expect("timed out waiting for socket frame")
}

async fn subscribe(
    ws: &mut Socket,
    board: &BoardId,
    cursor: Option<(u64, &str)>,
) -> (String, Vec<u64>) {
    let mut input = json!({"type":"subscribe_board", "reqId":"sub", "boardId":board});
    if let Some((seq, epoch)) = cursor {
        input["afterSeq"] = json!(seq);
        input["epoch"] = json!(epoch);
    }
    let frame: ClientFrame = serde_json::from_value(input).unwrap();
    ws.send(Message::text(serde_json::to_string(&frame).unwrap()))
        .await
        .unwrap();
    let mut received = Vec::new();
    loop {
        let frame = next_text(ws).await;
        if frame["type"] == "board_update" && frame["update"]["type"] == "event" {
            received.push(frame["update"]["event"]["seq"].as_u64().unwrap());
        }
        if frame["type"] == "command_result" && frame["reqId"] == "sub" {
            assert_eq!(frame["ok"], true, "{frame}");
            let epoch = frame["value"]["boardSubscription"]["summary"]["epoch"]
                .as_str()
                .unwrap()
                .to_owned();
            return (epoch, received);
        }
    }
}

/// One post as the person. An agent member may post only 20 times in 5 minutes.
async fn post(host: &Host, _owner: &ThreadId, board: &BoardId, index: usize) -> u64 {
    let input: BoardPostInput = serde_json::from_value(json!({
        "boardId":board, "kind":"progress", "text":"progress", "clientRequestId":format!("c08-{index}")
    })).unwrap();
    host.board()
        .service()
        .post(&BoardCaller::Person, input)
        .await
        .unwrap()
        .event
        .seq
}

#[tokio::test]
async fn socket_reconnect_recovers_each_post_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let (store, _) = LaneAStore::open(path).unwrap();
    let mut opts = HostOptions::new(
        path.to_path_buf(),
        1,
        "ui-token".into(),
        path.to_string_lossy().into_owned(),
    );
    opts.skills_home_dir = Some(path.join("no-home"));
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let start: ClientFrame = serde_json::from_value(json!({
        "type":"start_thread", "reqId":"owner", "clientRequestId":"owner", "kind":"user", "title":"owner",
        "modelSelection":{"instanceId":"codex", "model":"m"}
    })).unwrap();
    let owner = host.command(start).await.unwrap().thread_id.unwrap();
    let board = BoardId::for_owner(&owner);
    host.board()
        .create_board(
            owner.clone(),
            BoardTrustPartition::Personal,
            BoardEffectiveWakePolicy::BoardOnly,
        )
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let server = tokio::spawn(axum::serve(listener, router(Arc::new(host.clone()))).into_future());
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let (epoch, initial) = subscribe(&mut ws, &board, None).await;
    assert!(initial.is_empty());
    let mut posted = Vec::new();
    for index in 0..8 {
        posted.push(post(&host, &owner, &board, index).await);
    }
    let mut observed = Vec::new();
    while observed.len() < posted.len() {
        let frame = next_text(&mut ws).await;
        if frame["type"] == "board_update" && frame["update"]["type"] == "event" {
            observed.push(frame["update"]["event"]["seq"].as_u64().unwrap());
        }
    }
    assert_eq!(observed, posted);
    ws.close(None).await.unwrap();
    for index in 8..12 {
        posted.push(post(&host, &owner, &board, index).await);
    }
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let (_, mut replay) = subscribe(&mut ws, &board, Some((posted[7], &epoch))).await;
    while replay.len() < 4 {
        let frame = next_text(&mut ws).await;
        if frame["type"] == "board_update" && frame["update"]["type"] == "event" {
            replay.push(frame["update"]["event"]["seq"].as_u64().unwrap());
        }
    }
    assert_eq!(replay, posted[8..]);
    ws.close(None).await.unwrap();
    server.abort();
    let _ = server.await;
    host.shutdown().await;
}
