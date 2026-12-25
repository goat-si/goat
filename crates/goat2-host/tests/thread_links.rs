//! Links between threads (#7315) through the real server: a link an agent passes to a thread tool reads
//! exactly what the plain thread id reads, for a caller that may read other conversations and for one
//! that may not.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    BotSessionCapabilities, EngineConfig, FollowUpMode, LogEvent, ThreadCreated, ThreadId,
    ThreadKind,
};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::store::{LaneAStore, ThreadStore};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

const SESSION: &str = "019b7d00-0000-7000-8000-000000000001";
const SECRET: &str = "ONLY_IN_THE_IMPORTED_THREAD";

fn create(store: &LaneAStore, id: &str, ceiling: Option<BotSessionCapabilities>) {
    let engine: EngineConfig = serde_json::from_value(json!({
        "providerInstanceId": "codex", "modelSelection": {"instanceId": "codex", "model": "m"},
        "runtimeMode": "full-access", "cwd": "/tmp",
    }))
    .unwrap();
    let created = ThreadCreated {
        capability_ceiling: ceiling,
        kind: ThreadKind::User,
        title: id.into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine,
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    };
    store.create(&ThreadId::from(id), created).unwrap();
}

/// The thread.read answer an agent gets over MCP.
async fn read(url: &str, token: &str, thread: &str) -> Value {
    let call = json!({"path": "thread.read", "args": {"threadId": thread}});
    let answer = reqwest::Client::new()
        .post(url)
        .bearer_auth(token)
        .header("accept", "application/json, text/event-stream")
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "goat_call", "arguments": call}}))
        .send()
        .await
        .unwrap();
    let answer: Value = answer.json().await.unwrap();
    answer["result"]["structuredContent"].clone()
}

#[tokio::test]
async fn a_link_reads_what_the_thread_id_reads_and_no_more() {
    let dir = tempfile::tempdir().unwrap();
    let imported = format!("codex-{SESSION}");
    {
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        create(&store, &imported, None);
        let asked: LogEvent = serde_json::from_value(json!({
            "type": "input.accepted", "inputId": "i", "from": {"kind": "user"}, "mode": "followup",
            "text": SECRET, "attachments": [], "clientRequestId": "i", "startsRun": false,
        }))
        .unwrap();
        (store.append(&ThreadId::from(imported.as_str()), vec![asked])).unwrap();
        create(&store, "reader", None);
        let nothing = BotSessionCapabilities::NO_PERSONAL_CAPABILITIES;
        create(&store, "restricted", Some(nothing));
    }
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake.clone())))
        .await
        .unwrap();
    let ready = running.ready.clone();
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{}?token=ui-secret", ready.ws_url))
        .await
        .unwrap();
    let mut tokens = Vec::new();
    for thread in ["reader", "restricted"] {
        let send = json!({"type": "send_input", "reqId": thread, "clientRequestId": thread,
            "threadId": thread, "text": "go", "mode": "followup"});
        ws.send(Message::text(send.to_string())).await.unwrap();
        let token = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let started = fake.calls().into_iter().find_map(|call| match call {
                    FakeCall::Start {
                        thread_id,
                        mcp_token,
                        ..
                    } if thread_id.as_str() == thread => Some(mcp_token),
                    _ => None,
                });
                if let Some(token) = started
                    && fake.active_turn(&ThreadId::from(thread)).is_some()
                {
                    break token;
                }
                // The host's frames are read while waiting, so the socket never fills up.
                let _ = tokio::time::timeout(Duration::from_millis(20), ws.next()).await;
            }
        });
        tokens.push(token.await.expect("the agent started"));
    }
    let links = [
        format!("goat-thread://v1/{imported}"),
        format!("codex://threads/{SESSION}"),
    ];
    let plain = read(&ready.mcp_url, &tokens[0], &imported).await;
    assert!(plain.to_string().contains(SECRET), "{plain}");
    for link in &links {
        let linked = read(&ready.mcp_url, &tokens[0], link).await;
        assert_eq!(linked["status"], "ok", "{link}: {linked}");
        assert!(linked.to_string().contains(SECRET), "{link}: {linked}");
    }
    // A conversation that was not imported, for the caller that may read.
    let absent = "codex://threads/019b7d00-0000-7000-8000-00000000ffff";
    let missing = read(&ready.mcp_url, &tokens[0], absent).await;
    assert_eq!(missing["error"]["reason"], "thread_not_found", "{missing}");
    // The caller that may not read learns nothing, not even whether the thread exists.
    let refused = read(&ready.mcp_url, &tokens[1], &imported).await;
    assert_eq!(refused["error"]["reason"], "capability_denied", "{refused}");
    for link in links.iter().map(String::as_str).chain([absent]) {
        let linked = read(&ready.mcp_url, &tokens[1], link).await;
        assert_eq!(linked["error"], refused["error"], "{link}");
    }
    running.shutdown().await;
}
