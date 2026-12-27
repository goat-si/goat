/// A window whose app stopped taking messages is refused before the driver works on it.
#[cfg(windows)]
mod hung_window {
    use super::*;
    use crate::cua::window_liveness::test_window::{Answers, TestWindow};
    use rmcp::ServiceExt as _;
    use std::sync::Mutex;
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    /// A driver that, like a real one in a call to a hung app, never answers for "hung".
    async fn driver_stuck_on(hung: u64) -> (CuaDriver, Arc<Mutex<Vec<String>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            let (read_half, mut write_half) = tokio::io::split(server_io);
            let mut lines = BufReader::new(read_half).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let message: Value = serde_json::from_str(&line).unwrap();
                let Some(id) = message.get("id") else {
                    continue;
                };
                let result = if message["method"] == "initialize" {
                    json!({
                        "protocolVersion": "2024-11-05",
                        "capabilities": {"tools": {}},
                        "serverInfo": {
                            "name": "fake-cua-driver",
                            "version": crate::cua::pin::DRIVER_VERSION,
                        },
                    })
                } else {
                    let tool = message["params"]["name"].as_str().unwrap_or_default();
                    seen.lock().unwrap().push(tool.to_owned());
                    if message["params"]["arguments"]["window_id"] == json!(hung) {
                        continue;
                    }
                    json!({
                        "content": [{"type": "text", "text": "ok"}],
                        "structuredContent": {"ok": true},
                        "isError": false,
                    })
                };
                let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
                let line = format!("{reply}\n");
                if write_half.write_all(line.as_bytes()).await.is_err() {
                    return;
                }
            }
        });
        let client = ().serve(client_io).await.expect("in-memory MCP handshake");
        let app = admitted_app_from_id("com.example.notepad".to_owned());
        let driver = CuaDriver::from_test_mcp_service(
            client,
            crate::cua::pin::DRIVER_VERSION.to_owned(),
            capability_manifest(&[app], None),
        );
        (driver, asked)
    }

    fn in_seconds(seconds: u64) -> tokio::time::Instant {
        tokio::time::Instant::now() + Duration::from_secs(seconds)
    }

    #[tokio::test]
    async fn reads_and_inputs_to_a_hung_window_fail_fast_and_never_reach_the_driver() {
        let window = TestWindow::open(Answers::Never);
        let (driver, asked) = driver_stuck_on(window.id).await;
        let target = json!({"pid": 27016, "window_id": window.id});
        for tool in ["get_window_state", "click"] {
            let started = std::time::Instant::now();
            let reply = driver
                .call_envelope(tool, target.clone(), in_seconds(8))
                .await;
            let took = started.elapsed();
            let error = driver_error(&reply.envelope, Some(tool), Some(&target)).expect(tool);
            assert_eq!(error.code, "window_not_responding", "{tool}");
            assert!(!error.effect_started, "{tool}");
            assert!(took < Duration::from_secs(5), "{tool} took {took:?}");
        }
        assert!(asked.lock().unwrap().is_empty(), "the driver was asked");
    }

    #[tokio::test]
    async fn a_window_that_answers_reaches_the_driver() {
        let window = TestWindow::open(Answers::Always);
        let (driver, asked) = driver_stuck_on(0).await;
        let target = json!({"pid": 27016, "window_id": window.id});
        let reply = driver
            .call_envelope("get_window_state", target, in_seconds(8))
            .await;
        assert_eq!(reply.envelope["status"], "settled", "{}", reply.envelope);
        assert_eq!(*asked.lock().unwrap(), ["get_window_state"]);
    }
}
