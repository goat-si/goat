use super::*;
use goat2_contracts::MeshHello;

#[tokio::test(start_paused = true)]
async fn silent_reader_stops_writer_while_connection_is_held() {
    let (client, server) = tokio::io::duplex(16384);
    let socket = tokio_tungstenite::WebSocketStream::from_raw_socket(
        Box::pin(client) as PeerIo,
        tokio_tungstenite::tungstenite::protocol::Role::Client,
        None,
    )
    .await;
    let _server = server;
    let hello = PeerHello {
        hello: MeshHello {
            protocol_version: 1,
            min_protocol_version: 1,
            capabilities: vec![],
            host_version: "1".into(),
        },
        machine: serde_json::from_value(serde_json::json!({"nodeId":"peer", "name":"peer"}))
            .unwrap(),
    };
    let conn = MuxPeerConn::from_socket(socket, hello, 1, 1);
    tokio::time::advance(crate::remote_links::PEER_SILENCE_TIMEOUT + Duration::from_secs(1)).await;
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert!(conn.reader_task.is_finished(), "reader must stop");
    assert!(
        conn.writer_task.is_finished(),
        "writer must stop when reader exits"
    );
}

#[tokio::test(start_paused = true)]
async fn ping_is_answered_when_request_queue_is_full() {
    let (client, server) = tokio::io::duplex(256);
    let socket = tokio_tungstenite::WebSocketStream::from_raw_socket(
        Box::pin(client) as PeerIo,
        tokio_tungstenite::tungstenite::protocol::Role::Client,
        None,
    )
    .await;
    let mut server = tokio_tungstenite::WebSocketStream::from_raw_socket(
        server,
        tokio_tungstenite::tungstenite::protocol::Role::Server,
        None,
    )
    .await;
    let hello = PeerHello {
        hello: MeshHello {
            protocol_version: 1,
            min_protocol_version: 1,
            capabilities: vec![],
            host_version: "1".into(),
        },
        machine: serde_json::from_value(serde_json::json!({"nodeId":"peer", "name":"peer"}))
            .unwrap(),
    };
    let conn = MuxPeerConn::from_socket(socket, hello, 1, 1);
    conn.req_tx.send("x".repeat(16384)).await.unwrap();
    tokio::task::yield_now().await;
    for _ in 0..64 {
        conn.req_tx.try_send("request".into()).unwrap();
    }
    server
        .send(Message::Text(
            serde_json::to_string(&HostFrame::Ping { at: "now".into() })
                .unwrap()
                .into(),
        ))
        .await
        .unwrap();
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    let result = tokio::time::timeout(Duration::from_secs(1), async {
        while let Some(Ok(msg)) = server.next().await {
            if let Message::Text(text) = msg {
                if matches!(
                    serde_json::from_str::<ClientFrame>(&text),
                    Ok(ClientFrame::Pong { .. })
                ) {
                    return true;
                }
            }
        }
        false
    })
    .await;
    assert_eq!(
        result,
        Ok(true),
        "ping must receive a pong despite a full request queue"
    );
}
