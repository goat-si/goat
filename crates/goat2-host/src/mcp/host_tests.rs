//! MCP router tests that open a whole `Host` (PART_HOT Wave 2 W2-mcp): they stay in the facade, which
//! sees both the router (goat2-host-mcp) and core. The module keeps the name `tests` so test names
//! do not change.

use super::*;
use crate::api::McpHost;
use goat2_contracts::{RunId, ThreadId, ThreadKind};
use serde_json::{Value, json};
use std::sync::Arc;

// Copies of the JSON-RPC helpers in goat2-host-mcp's `mcp/tests.rs`.
async fn rpc(url: &str, token: &str, method: &str, params: Value) -> Value {
    let res = reqwest::Client::new()
        .post(url)
        .bearer_auth(token)
        .header("accept", "application/json, text/event-stream")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
        .send()
        .await
        .unwrap();
    let status = res.status();
    let text = res.text().await.unwrap();
    assert!(status.is_success(), "{status}: {text}");
    serde_json::from_str(&text).unwrap()
}
async fn call(url: &str, token: &str, name: &str, args: Value) -> Value {
    let r = rpc(
        url,
        token,
        "tools/call",
        json!({"name":name,"arguments":args}),
    )
    .await;
    let result = &r["result"];
    let text = result["content"][0]["text"].as_str().unwrap();
    let value: Value = serde_json::from_str(text).unwrap();
    if text.len() <= outbound::STRUCTURED_CONTENT_DUPLICATE_MAX_BYTES {
        assert_eq!(result["structuredContent"], value);
    } else {
        assert!(
            result.get("structuredContent").is_none(),
            "large payload should not be duplicated into structuredContent"
        );
    }
    assert_eq!(result["isError"], value["status"] == "error");
    value
}

#[tokio::test]
async fn real_host_unvalidated_token_does_not_record_a_cell_or_key() {
    use crate::{
        core::{Host, HostOptions},
        engine::fake::{FakeEngine, FakeScript},
        stall::StallRecorder,
        store::LaneAStore,
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let (store, _) = LaneAStore::open(path).unwrap();
    let host = Arc::new(
        Host::open(
            HostOptions::new(path.to_path_buf(), 7, "ui".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(path).unwrap(),
        )
        .unwrap(),
    );
    let thread = ThreadId::from("screen-test-thread");
    let run = RunId::from("screen-test-run");
    host.runtime_update(&thread, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.process_generation = 3;
        rt.session_alive = true;
        rt.active_run = Some(run.clone());
    });
    let bearer = host.issue_token(&thread, 3, true);
    let surface = Arc::new(goat2_host_mcp_dispatch::McpSurface((*host).clone()));
    let grant = surface.grant(&bearer).unwrap();
    let caller = surface.caller(&grant).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(axum::serve(listener, router(surface.clone())).into_future());
    let url = format!("http://{address}/mcp");
    let args = json!({"code":"return CELL_CANARY", "title":"TITLE_CANARY", "invocationToken":format!("scrnv1_{}", "A".repeat(43))});
    let direct = call(&url, &bearer, "goat_screen_run", args.clone()).await;
    let nested = call(
        &url,
        &bearer,
        "goat_call",
        json!({"path":"screen.run", "args":args.clone()}),
    )
    .await;
    assert_eq!(direct, nested);
    assert_eq!(direct["error"]["code"], "failed_precondition");
    assert_eq!(
        direct["error"]["reason"],
        "screen_invocation_token_unvalidated"
    );
    assert_eq!(direct["error"]["retryable"], false);
    assert!(!direct.to_string().contains("CANARY"));
    assert!(!path.join("threads").join(thread.as_str()).exists());
    let db_path = path.join("mcp-keys/mcp-keys.sqlite");
    let db = rusqlite::Connection::open(&db_path).unwrap();
    let rows: i64 = db
        .query_row("SELECT count(*) FROM mcp_keys", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0);
    for file in [
        db_path.clone(),
        db_path.with_file_name("mcp-keys.sqlite-wal"),
    ] {
        if file.exists() {
            let bytes = std::fs::read(file).unwrap();
            for canary in [
                "CELL_CANARY",
                "TITLE_CANARY",
                args["invocationToken"].as_str().unwrap(),
            ] {
                assert!(
                    !bytes
                        .windows(canary.len())
                        .any(|part| part == canary.as_bytes())
                );
            }
        }
    }
    host.runtime_update(&thread, |rt| rt.stopping = true);
    assert_eq!(
        call(
            &url,
            &bearer,
            "goat_screen_run",
            json!({"code":"return 1+1"})
        )
        .await["error"]["reason"],
        "screen_stopped"
    );
    assert!(!path.join("threads").join(thread.as_str()).exists());
    host.runtime_update(&thread, |rt| rt.active_run = None);
    let result = surface
        .screen_run(&caller, serde_json::from_value(args).unwrap(), true)
        .await;
    let value = serde_json::to_value(result).unwrap();
    assert_eq!(value["error"]["reason"], "no_active_run");
    assert_eq!(
        call(&url, &bearer, "goat_screen_run", json!({"code":"x"})).await["error"]["reason"],
        "no_active_run"
    );
    host.runtime_update(&thread, |rt| rt.process_generation = 4);
    assert_eq!(
        call(&url, &bearer, "goat_screen_run", json!({"code":"x"})).await["error"]["reason"],
        "stale_process_generation"
    );
}
