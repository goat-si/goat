use super::*;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[tokio::test(start_paused = true)]
async fn optional_goal_read_timeout_keeps_the_connection_usable() {
    let (client_write, server_read) = tokio::io::duplex(4096);
    let (mut server_write, client_read) = tokio::io::duplex(4096);
    let (connection, _inbound) = Connection::start(client_write, client_read, None);
    let mut server_read = BufReader::new(server_read);
    let read = {
        let connection = connection.clone();
        tokio::spawn(async move {
            connection
                .optional_read("thread/goal/get", &json!({}), Duration::from_secs(10))
                .await
        })
    };
    let mut line = String::new();
    server_read.read_line(&mut line).await.unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap()["method"],
        "thread/goal/get"
    );
    tokio::time::advance(Duration::from_secs(11)).await;
    assert!(matches!(
        read.await.unwrap(),
        Err(CallError::Deadline { .. })
    ));
    assert!(!connection.is_closed());
    let later = {
        let connection = connection.clone();
        tokio::spawn(async move { connection.request_value("test/later", &json!({})).await })
    };
    line.clear();
    server_read.read_line(&mut line).await.unwrap();
    let request: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(request["method"], "test/later");
    server_write
        .write_all(format!("{}\n", json!({"id":request["id"], "result":{"ok":true}})).as_bytes())
        .await
        .unwrap();
    assert_eq!(later.await.unwrap().unwrap(), json!({"ok":true}));
    connection.close_input();
}

#[tokio::test]
async fn non_utf8_byte_in_stdout_does_not_close_connection() {
    let (client_write, server_read) = tokio::io::duplex(4096);
    let (mut server_write, client_read) = tokio::io::duplex(4096);
    let (connection, mut inbound) = Connection::start(client_write, client_read, None);
    let mut server_read = BufReader::new(server_read);

    let call = {
        let connection = connection.clone();
        tokio::spawn(async move { connection.request_value("test/ping", &json!({})).await })
    };
    let mut req_line = String::new();
    server_read.read_line(&mut req_line).await.unwrap();
    let req: Value = serde_json::from_str(&req_line).unwrap();

    // Send a line with an invalid UTF-8 byte before the valid JSON-RPC response.
    server_write
        .write_all(b"{\"method\":\"noisy\",\"params\":{\"raw\":\"\xff\xfe\"}}\n")
        .await
        .unwrap();
    server_write
        .write_all(format!("{}\n", json!({"id": req["id"], "result": {"ok": true}})).as_bytes())
        .await
        .unwrap();
    server_write.flush().await.unwrap();

    let answer = call.await.unwrap();
    assert_eq!(
        answer,
        Ok(json!({"ok": true})),
        "invalid UTF-8 byte must not terminate the live Codex connection"
    );
    assert!(!connection.is_closed());
    connection.close_input();
    drop(server_write);
    while let Some(msg) = inbound.recv().await {
        if matches!(msg, Inbound::Closed) {
            break;
        }
    }
}

#[tokio::test]
async fn oversized_stdout_line_is_discarded_and_subsequent_frame_is_processed() {
    let (client_write, server_read) = tokio::io::duplex(4096);
    let (mut server_write, client_read) = tokio::io::duplex(4096);
    let (connection, mut inbound) = Connection::start_with_max_line_bytes(
        client_write,
        client_read,
        None,
        TransportConfig::default(),
        128,
    );
    let mut server_read = BufReader::new(server_read);

    let call = {
        let connection = connection.clone();
        tokio::spawn(async move { connection.request_value("test/after-big", &json!({})).await })
    };
    let mut req_line = String::new();
    server_read.read_line(&mut req_line).await.unwrap();
    let req: Value = serde_json::from_str(&req_line).unwrap();

    // Send a 512-byte oversized line (> 128-byte cap), followed by a valid response frame.
    let mut oversized = vec![b'a'; 512];
    oversized.push(b'\n');
    server_write.write_all(&oversized).await.unwrap();
    server_write
        .write_all(format!("{}\n", json!({"id": req["id"], "result": {"after": true}})).as_bytes())
        .await
        .unwrap();
    server_write.flush().await.unwrap();

    let answer = call.await.unwrap();
    assert_eq!(answer, Ok(json!({"after": true})));
    assert!(!connection.is_closed());

    let mut saw_oversized_diag = false;
    connection.close_input();
    drop(server_write);
    while let Some(msg) = inbound.recv().await {
        match msg {
            Inbound::Diagnostic(text) if text.contains("discarded oversized stdout line") => {
                saw_oversized_diag = true;
            }
            Inbound::Closed => break,
            _ => {}
        }
    }
    assert!(
        saw_oversized_diag,
        "oversized line drop must emit an Inbound::Diagnostic warning"
    );
}
