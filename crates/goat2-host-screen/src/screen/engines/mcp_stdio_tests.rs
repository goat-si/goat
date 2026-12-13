use super::fake::{serve, tool_text};
use super::*;
use std::sync::Arc;
use std::time::Duration;

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

#[tokio::test]
async fn handshake_lists_tools_and_calls_answer_text() {
    let (read, write, calls, _) = serve(
        &["repl", "exec"],
        Arc::new(|params| {
            assert_eq!(params["name"], "repl");
            Some(tool_text(
                &format!("ran {}", params["arguments"]["code"].as_str().unwrap()),
                false,
            ))
        }),
    );
    let mut client = McpStdio::new(read, write);
    assert_eq!(
        client.initialize("test", soon()).await.unwrap(),
        ["repl", "exec"]
    );
    let out = client
        .call_tool("repl", json!({"code": "1"}), soon())
        .await
        .unwrap();
    assert_eq!(
        out,
        ToolOutput {
            text: "ran 1".into(),
            is_error: false
        }
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn tool_errors_and_rpc_errors_are_told_apart() {
    let (read, write, _, _) = serve(
        &["repl"],
        Arc::new(|_| Some(tool_text("Error: boom", true))),
    );
    let mut client = McpStdio::new(read, write);
    client.initialize("test", soon()).await.unwrap();
    let out = client.call_tool("repl", json!({}), soon()).await.unwrap();
    assert!(out.is_error);
    assert_eq!(out.text, "Error: boom");

    // A raw server: a notification, a stale answer, then a JSON-RPC error for the call.
    let (client_side, server_side) = tokio::io::duplex(4096);
    let (read, write) = tokio::io::split(client_side);
    let mut client = McpStdio::new(Box::new(read), Box::new(write));
    let server = tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(server_side);
        let mut lines = BufReader::new(read).lines();
        let _request = lines.next_line().await.unwrap().unwrap();
        write
            .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/message\"}\n\n{\"jsonrpc\":\"2.0\",\"id\":99,\"result\":{}}\n{\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{\"code\":-32602,\"message\":\"bad title\"}}\n")
            .await
            .unwrap();
        lines
    });
    let err = client
        .call_tool("repl", json!({}), soon())
        .await
        .unwrap_err();
    assert_eq!(err, McpError::Rpc("bad title".into()));
    drop(server.await.unwrap());
}

#[tokio::test]
async fn an_unanswered_call_times_out_and_a_closed_server_ends_the_session() {
    let (read, write, calls, _) = serve(&["repl"], Arc::new(|_| None));
    let mut client = McpStdio::new(read, write);
    client.initialize("test", soon()).await.unwrap();
    let err = client
        .call_tool(
            "repl",
            json!({}),
            Instant::now() + Duration::from_millis(100),
        )
        .await
        .unwrap_err();
    assert_eq!(err, McpError::Timeout);
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);

    // The server is gone before the request: it was never written, so it cannot have run.
    let (client_side, server_side) = tokio::io::duplex(4096);
    drop(server_side);
    let (read, write) = tokio::io::split(client_side);
    let mut client = McpStdio::new(Box::new(read), Box::new(write));
    assert_eq!(
        client.initialize("test", soon()).await.unwrap_err(),
        McpError::NotSent
    );

    // The server reads the request and exits: it may have run.
    let (read, write, _, _) = serve(
        &["repl"],
        Arc::new(|_| Some(json!({super::fake::CLOSE: true}))),
    );
    let mut client = McpStdio::new(read, write);
    client.initialize("test", soon()).await.unwrap();
    assert_eq!(
        client
            .call_tool("repl", json!({}), soon())
            .await
            .unwrap_err(),
        McpError::Closed
    );
}

#[tokio::test]
async fn a_half_read_answer_survives_a_deadline_and_keeps_the_framing() {
    let (client_side, server_side) = tokio::io::duplex(4096);
    let (read, write) = tokio::io::split(client_side);
    let mut client = McpStdio::new(Box::new(read), Box::new(write));
    let (go_on, wait) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(server_side);
        let mut lines = BufReader::new(read).lines();
        let _first = lines.next_line().await.unwrap().unwrap();
        // Half of the answer to call 1, then nothing until the client gave up on it.
        write
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,")
            .await
            .unwrap();
        write.flush().await.unwrap();
        wait.await.unwrap();
        let _second = lines.next_line().await.unwrap().unwrap();
        write
            .write_all(b"\"result\":{\"content\":[]}}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"two\"}]}}\n")
            .await
            .unwrap();
        lines
    });
    let late = client
        .call_tool(
            "repl",
            json!({}),
            Instant::now() + Duration::from_millis(100),
        )
        .await
        .unwrap_err();
    assert_eq!(late, McpError::Timeout);
    go_on.send(()).unwrap();
    let out = client.call_tool("repl", json!({}), soon()).await.unwrap();
    assert_eq!(
        out.text, "two",
        "the late answer to call 1 is skipped whole"
    );
    drop(server.await.unwrap());
}

#[tokio::test]
async fn garbage_is_a_protocol_error() {
    let (client_side, server_side) = tokio::io::duplex(4096);
    let (read, write) = tokio::io::split(client_side);
    let mut client = McpStdio::new(Box::new(read), Box::new(write));
    let server = tokio::spawn(async move {
        let (read, mut write) = tokio::io::split(server_side);
        let mut lines = BufReader::new(read).lines();
        let _ = lines.next_line().await;
        write.write_all(b"not json\n").await.unwrap();
        lines
    });
    assert_eq!(
        client.initialize("test", soon()).await.unwrap_err(),
        McpError::Protocol("not JSON")
    );
    drop(server.await.unwrap());
}

#[tokio::test]
async fn tool_output_past_the_cap_fails_the_call() {
    let (read, write, _, _) = serve(
        &["repl"],
        Arc::new(|_| {
            let part = "x".repeat(MAX_TOOL_OUTPUT_BYTES / 2);
            Some(json!({"content": [
                {"type": "text", "text": part},
                {"type": "text", "text": part},
            ]}))
        }),
    );
    let mut client = McpStdio::new(read, write);
    client.initialize("test", soon()).await.unwrap();
    assert_eq!(
        client.call_tool("repl", json!({}), soon()).await,
        Err(McpError::Protocol("tool output too large"))
    );
}
