//! End to end through the real server: UI WebSocket (token, command, subscription, streamed
//! text) and agent MCP over HTTP with the thread's per-process token.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

/// A UI WebSocket client: frames in, and pongs out ([next_json]).
trait Client:
    StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + SinkExt<Message> + Unpin
{
}
impl<T> Client for T where
    T: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>>
        + SinkExt<Message>
        + Unpin
{
}

/// The next text frame. The host's heartbeat ping is answered with the pong the app sends
/// (apps/web/src/host/store.ts) and skipped: a run past the 30 s ping interval would otherwise
/// read it among the frames it asserts on, and a client silent for three intervals is dropped.
async fn next_json(ws: &mut impl Client) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = msg {
            let frame: Value = serde_json::from_str(&text).unwrap();
            if frame["type"] == "ping" {
                let pong = json!({"type": "pong", "at": frame["at"]}).to_string();
                let _ = ws.send(Message::text(pong)).await;
                continue;
            }
            return frame;
        }
    }
}

async fn until(ws: &mut impl Client, pred: impl Fn(&Value) -> bool) -> (Value, Vec<Value>) {
    let mut seen = Vec::new();
    loop {
        let frame = next_json(ws).await;
        if pred(&frame) {
            return (frame, seen);
        }
        seen.push(frame);
    }
}

async fn mcp(url: &str, token: &str, method: &str, params: Value) -> (u16, Value) {
    let res = reqwest::Client::new()
        .post(url)
        .bearer_auth(token)
        .header("accept", "application/json, text/event-stream")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
        .send()
        .await
        .unwrap();
    let status = res.status().as_u16();
    let text = res.text().await.unwrap();
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

#[tokio::test]
async fn ui_and_agent_paths_through_the_real_server() {
    // The host resolves the screen helper at target/<profile>/goat2-screen-cell.
    goat2_host::screen::test_support::ensure_helper();
    let dir = tempfile::tempdir().unwrap();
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
    let health = reqwest::get(format!("http://127.0.0.1:{}/health", ready.port))
        .await
        .unwrap();
    assert_eq!(health.status(), 200);

    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{}?token=ui-secret", ready.ws_url))
        .await
        .unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_cards","subId":"cards"}).to_string(),
    ))
    .await
    .unwrap();
    let (_, before) = until(&mut ws, |f| f["type"] == "cards_caught_up").await;
    assert!(
        before
            .iter()
            .any(|f| f["type"] == "bot_changed" && f["bot"]["role"] == "main"),
        "main bot GOAT exists"
    );

    // The providers subscription answers with the list (the fake cannot probe: a warning row).
    ws.send(Message::text(
        json!({"type":"subscribe_providers","subId":"providers"}).to_string(),
    ))
    .await
    .unwrap();
    let (list, _) = until(&mut ws, |f| {
        f["type"] == "providers" && f["subId"] == "providers"
    })
    .await;
    assert_eq!(list["providers"][0]["instanceId"], "codex", "{list}");
    assert_eq!(list["providers"][0]["probe"]["status"], "warning", "{list}");
    assert_eq!(list["providerHandoff"], true, "{list}");

    ws.send(Message::text(json!({
        "type":"start_thread","reqId":"r1","clientRequestId":"c1","kind":"user","title":"hello",
        "modelSelection":{"instanceId":"codex","model":"m"},"runtimeMode":"full-access","cwd":"/tmp","text":"hi there"
    }).to_string())).await.unwrap();
    let (result, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "r1"
    })
    .await;
    assert_eq!(result["ok"], true, "{result}");
    let thread_id = result["value"]["threadId"].as_str().unwrap().to_owned();

    ws.send(Message::text(
        json!({"type":"subscribe_thread","subId":"t","threadId":thread_id}).to_string(),
    ))
    .await
    .unwrap();
    until(&mut ws, |f| {
        f["type"] == "thread_caught_up" && f["subId"] == "t"
    })
    .await;

    // Wait for the engine turn, then act as the agent over MCP with the thread's token.
    let token = loop {
        if let Some(token) = fake.calls().into_iter().find_map(|c| match c {
            FakeCall::Start { mcp_token, .. } => Some(mcp_token),
            _ => None,
        }) && fake.active_turn(&thread_id.as_str().into()).is_some()
        {
            break token;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let (status, _) = mcp(&ready.mcp_url, "wrong", "tools/list", json!({})).await;
    assert_eq!(status, 401);
    let (status, list) = mcp(&ready.mcp_url, &token, "tools/list", json!({})).await;
    assert_eq!(status, 200);
    let names: Vec<_> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, vec!["goat_describe", "goat_call", "goat_screen_run"]);
    let (_, refused) = mcp(&ready.mcp_url, &token, "tools/call", json!({
        "name":"goat_screen_run", "arguments":{"code":"return 1+1", "invocationToken":format!("scrnv1_{}", "A".repeat(43))}
    })).await;
    assert_eq!(
        refused["result"]["structuredContent"]["error"]["reason"],
        "screen_invocation_token_unvalidated",
        "{refused}"
    );
    let (_, cell) = mcp(
        &ready.mcp_url,
        &token,
        "tools/call",
        json!({
            "name":"goat_screen_run", "arguments":{"code":"return 1+1", "title":"private title"}
        }),
    )
    .await;
    assert_eq!(
        cell["result"]["structuredContent"]["value"]["value"], 2,
        "{cell}"
    );
    let cell_id = cell["result"]["structuredContent"]["value"]["cellId"]
        .as_str()
        .unwrap();
    let log = std::fs::read_to_string(
        dir.path()
            .join("threads")
            .join(&thread_id)
            .join("goat.jsonl"),
    )
    .unwrap();
    let rows: Vec<Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|line: &Value| line["item"]["id"] == cell_id)
        .collect();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0]["item"]["title"].is_null());
    assert!(!log.contains("private title"));
    let (_, truncated) = mcp(
        &ready.mcp_url,
        &token,
        "tools/call",
        json!({
            "name":"goat_screen_run", "arguments":{"code":"return 'abcdefgh'", "limits":{"returnBytes":2}}
        }),
    )
    .await;
    assert_eq!(
        truncated["result"]["structuredContent"]["value"]["status"], "resource_exhausted",
        "{truncated}"
    );
    assert!(
        truncated["result"]["structuredContent"]["value"]["truncated"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "value")
    );
    let (_, failed) = mcp(
        &ready.mcp_url,
        &token,
        "tools/call",
        json!({
            "name":"goat_screen_run", "arguments":{"code":"return await screen.listTabs()"}
        }),
    )
    .await;
    assert_eq!(
        failed["result"]["structuredContent"]["value"]["error"]["code"], "browser_unavailable",
        "{failed}"
    );
    let (_, sent) = mcp(&ready.mcp_url, &token, "tools/call", json!({"name":"goat_call","arguments":{"path":"user.send","args":{"kind":"ack","text":"on it"}}})).await;
    assert_eq!(
        sent["result"]["structuredContent"]["status"], "ok",
        "{sent}"
    );
    let (_, child) = mcp(
        &ready.mcp_url,
        &token,
        "tools/call",
        json!({"name":"goat_call","arguments":{"path":"thread.start","args":{"task":"x"}}}),
    )
    .await;
    assert_eq!(
        child["result"]["structuredContent"]["status"], "ok",
        "a user thread may start a worker: {child}"
    );

    // Reasoning streams live, survives a mid-stream join, and is never persisted as a delta.
    let tid = goat2_contracts::ThreadId::from(thread_id.as_str());
    let turn = fake.active_turn(&tid).unwrap();
    let item_id = goat2_contracts::ItemId::from("reasoning-item");
    let log_path = dir
        .path()
        .join("threads")
        .join(&thread_id)
        .join("goat.jsonl");
    // Provider-shaped tool items must be scrubbed before live publication and persistence.
    let mut screen_earlier = Vec::new();
    let source = format!("SOURCE_CANARY{}", "a".repeat(65536 - "SOURCE_CANARY".len()));
    for (id, name, input) in [
        (
            "screen-direct",
            "mcp__goat__goat_screen_run",
            json!({"code":source,"invocationToken":"TOKEN_CANARY"}),
        ),
        (
            "screen-nested",
            "mcp__goat__goat_call",
            json!({"path":"goat_screen_run","args":{"code":source,"invocationToken":"TOKEN_CANARY"}}),
        ),
        (
            "screen-acp",
            "Run mcp_goat_goat_screen_run?",
            json!({"code":"return SOURCE_CANARY"}),
        ),
        (
            "screen-acp-conflicting-tool-name",
            "goat_call",
            json!({"path":"screen.run","args":{"code":"return SOURCE_CANARY"},"tool_name":"other__read"}),
        ),
        (
            "screen-grok-direct",
            "use_tool",
            json!({"server":"goat","tool":"goat_screen_run","arguments":{"code":source,"invocationToken":"TOKEN_CANARY"}}),
        ),
        (
            "screen-grok-dispatch",
            "use_tool",
            json!({"server":"goat","tool":"goat_call","arguments":{"path":"screen.run","args":{"code":source,"invocationToken":"TOKEN_CANARY"}}}),
        ),
        (
            "screen-antigravity-dispatch",
            "MCP Tool goat_call",
            json!({"ServerName":"goat","ToolName":"goat_call","Arguments":{"path":"screen.run","args":{"code":source,"invocationToken":"TOKEN_CANARY"}}}),
        ),
    ] {
        let item_id = goat2_contracts::ItemId::from(id);
        let mut item = goat2_host::engine::fake::assistant_item(&tid, &item_id, &turn, "unused");
        item.title = Some("TITLE_CANARY".into());
        item.body = goat2_contracts::TurnItemBody::DynamicTool {
            tool_name: Some(name.into()),
            input,
            output: Some(json!("OUTPUT_CANARY")),
            output_omitted: None,
            tool_summary: Some("SUMMARY_CANARY".into()),
            output_meta: None,
        };
        assert!(fake.emit(
            &tid,
            goat2_engine_api::EngineEvent::ItemStarted {
                turn_id: turn.clone(),
                item: Box::new(item.clone())
            }
        ));
        let (live, preceding) = until(&mut ws, |f| {
            f["type"] == "item_started" && f["item"]["id"] == id
        })
        .await;
        screen_earlier.extend(preceding);
        assert!(fake.emit(
            &tid,
            goat2_engine_api::EngineEvent::ItemCompleted {
                turn_id: turn.clone(),
                item: Box::new(item),
                locator: None
            }
        ));
        let (stored, preceding) = until(&mut ws, |f| {
            f["type"] == "thread_event"
                && f["line"]["type"] == "item.completed"
                && f["line"]["item"]["id"] == id
        })
        .await;
        screen_earlier.extend(preceding);
        for value in [
            live.to_string().into_bytes(),
            stored.to_string().into_bytes(),
            std::fs::read(&log_path).unwrap(),
        ] {
            for canary in [
                "SOURCE_CANARY",
                "TOKEN_CANARY",
                "TITLE_CANARY",
                "OUTPUT_CANARY",
                "SUMMARY_CANARY",
            ] {
                assert!(
                    !value
                        .windows(canary.len())
                        .any(|bytes| bytes == canary.as_bytes()),
                    "screen content reached a live frame or log"
                );
            }
        }
    }
    // Running items reach current and late subscribers, without touching the log.
    let before_started = std::fs::read(&log_path).unwrap();
    let live_id = goat2_contracts::ItemId::from("tool-live");
    let live_item = goat2_host::engine::fake::assistant_item(&tid, &live_id, &turn, "running tool");
    assert!(fake.emit(
        &tid,
        goat2_engine_api::EngineEvent::ItemStarted {
            turn_id: turn.clone(),
            item: Box::new(live_item.clone())
        }
    ));
    let (frame, mut live_earlier) = until(&mut ws, |f| f["type"] == "item_started").await;
    live_earlier.extend(screen_earlier);
    assert_eq!(frame["item"]["id"], "tool-live");
    // The borrowed live frame has the contract's shape (lane E review note).
    assert!(matches!(
        serde_json::from_value::<goat2_contracts::HostFrame>(frame.clone()).unwrap(),
        goat2_contracts::HostFrame::ItemStarted { .. }
    ));
    assert_eq!(std::fs::read(&log_path).unwrap(), before_started);
    let (mut late, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", ready.ws_url))
            .await
            .unwrap();
    late.send(Message::text(
        json!({"type":"subscribe_thread","subId":"late","threadId":thread_id}).to_string(),
    ))
    .await
    .unwrap();
    let (frame, _) = until(&mut late, |f| f["type"] == "item_started").await;
    assert_eq!(frame["item"]["id"], "tool-live");
    assert!(fake.emit(
        &tid,
        goat2_engine_api::EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: Box::new(live_item),
            locator: None
        }
    ));
    let (_, preceding) = until(&mut ws, |f| {
        f["type"] == "thread_event"
            && f["line"]["type"] == "item.completed"
            && f["line"]["item"]["id"] == "tool-live"
    })
    .await;
    live_earlier.extend(preceding);
    let marker = goat2_host::engine::fake::assistant_item(
        &tid,
        &goat2_contracts::ItemId::from("tool-marker"),
        &turn,
        "other tool",
    );
    assert!(fake.emit(
        &tid,
        goat2_engine_api::EngineEvent::ItemStarted {
            turn_id: turn.clone(),
            item: Box::new(marker)
        }
    ));
    let (_, preceding) = until(&mut ws, |f| {
        f["type"] == "item_started" && f["item"]["id"] == "tool-marker"
    })
    .await;
    live_earlier.extend(preceding);
    let (mut after_completion, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", ready.ws_url))
            .await
            .unwrap();
    after_completion
        .send(Message::text(
            json!({"type":"subscribe_thread","subId":"after","threadId":thread_id}).to_string(),
        ))
        .await
        .unwrap();
    let (_, replayed) = until(&mut after_completion, |f| {
        f["type"] == "item_started" && f["item"]["id"] == "tool-marker"
    })
    .await;
    assert!(
        !replayed
            .iter()
            .any(|f| f["type"] == "item_started" && f["item"]["id"] == "tool-live")
    );
    late.close(None).await.unwrap();
    after_completion.close(None).await.unwrap();
    let before_delta = std::fs::read(&log_path).unwrap();
    assert!(fake.emit(
        &tid,
        goat2_engine_api::EngineEvent::ContentDelta {
            turn_id: turn.clone(),
            item_id: item_id.clone(),
            stream_kind: goat2_contracts::ContentStreamKind::ReasoningText,
            text: "thinking".into(),
        }
    ));
    let (reasoning, mut earlier_lines) = until(&mut ws, |f| {
        f["type"] == "text_append" && f["itemId"] == "reasoning-item"
    })
    .await;
    earlier_lines.extend(live_earlier);
    assert_eq!(reasoning["streamKind"], "reasoning_text");
    assert_eq!(reasoning["text"], "thinking");
    assert!(fake.content_delta(
        &tid,
        item_id.clone(),
        goat2_contracts::ContentStreamKind::PlanText,
        " again"
    ));
    let (next, _) = until(&mut ws, |f| {
        f["type"] == "text_append" && f["itemId"] == "reasoning-item"
    })
    .await;
    assert_eq!(next["offset"], 8);
    assert_eq!(next["streamKind"], "reasoning_text");
    assert_eq!(next["text"], " again");
    assert_eq!(std::fs::read(&log_path).unwrap(), before_delta);
    let (mut joined, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", ready.ws_url))
            .await
            .unwrap();
    joined
        .send(Message::text(
            json!({"type":"subscribe_thread","subId":"join","threadId":thread_id}).to_string(),
        ))
        .await
        .unwrap();
    let (snapshot, _) = until(&mut joined, |f| f["type"] == "text_append").await;
    assert_eq!(snapshot["streamKind"], "reasoning_text");
    assert_eq!(snapshot["offset"], 0);
    assert_eq!(snapshot["text"], "thinking again");
    let mut item = goat2_host::engine::fake::assistant_item(&tid, &item_id, &turn, "thinking");
    item.body = goat2_contracts::TurnItemBody::Reasoning {
        text: "thinking".into(),
        streaming: false,
    };
    assert!(fake.emit(
        &tid,
        goat2_engine_api::EngineEvent::ItemCompleted {
            turn_id: turn,
            item: Box::new(item),
            locator: None
        }
    ));
    let (completed, _) = until(&mut ws, |f| {
        f["type"] == "thread_event" && f["line"]["type"] == "item.completed"
    })
    .await;
    assert_eq!(completed["line"]["item"]["id"], "reasoning-item");
    joined.close(None).await.unwrap();

    // Streamed text then the finished item and run end reach the subscriber.
    fake.finish_turn(&thread_id.as_str().into(), "hello back");
    let (append, mut lines) = until(&mut ws, |f| f["type"] == "text_append").await;
    assert_eq!(append["text"], "hello back");
    assert_eq!(append["offset"], 0);
    assert!(append.get("streamKind").is_none());
    let (_, rest) = until(&mut ws, |f| {
        f["type"] == "thread_event" && f["line"]["type"] == "run.finished"
    })
    .await;
    lines.append(&mut earlier_lines);
    lines.extend(rest);
    assert!(
        lines
            .iter()
            .any(|f| f["type"] == "thread_event" && f["line"]["type"] == "user.notified")
    );
    assert!(
        lines
            .iter()
            .any(|f| f["type"] == "thread_event" && f["line"]["type"] == "item.completed")
    );

    // After the run the token no longer names an active run: refused, nothing written.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let (_, refused) = mcp(&ready.mcp_url, &token, "tools/call", json!({"name":"goat_call","arguments":{"path":"user.send","args":{"kind":"result","text":"late"}}})).await;
    assert_eq!(
        refused["result"]["structuredContent"]["status"], "error",
        "{refused}"
    );
    assert_eq!(
        refused["result"]["structuredContent"]["error"]["reason"],
        "no_active_run"
    );
    ws.close(None).await.unwrap();
    drop(ws);
    running.shutdown().await;

    // The next start on the same folder is a new generation, and the GOAT bot is not duplicated.
    // Connection tasks wind down after the client closed; the store lock goes with them.
    let started = std::time::Instant::now();
    let again = loop {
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
        match goat2_host::server::start_with_engine(cfg, Some(Arc::new(fake.clone()))).await {
            Ok(running) => break running,
            Err(goat2_host::server::StartError::AlreadyRunning { .. })
                if started.elapsed() < Duration::from_secs(30) =>
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(err) => panic!("{err}"),
        }
    };
    assert_eq!(again.ready.generation, ready.generation + 1);
    assert_eq!(
        again
            .host
            .store()
            .cards()
            .iter()
            .filter(|c| c.kind == goat2_contracts::ThreadKind::Bot)
            .count(),
        1
    );
    again.shutdown().await;
}

/// A real Codex turn through the host: the UI WebSocket starts a thread, lane B's driver runs
/// it on the installed `codex` (0.167.0), and the run ends with the agent's answer stored.
/// Needs `codex` signed in; run with
/// `cargo test -p goat2-host --test end_to_end -- --ignored real_codex` (model via
/// `GOAT2_E2E_CODEX_MODEL`, default gpt-6.1-terra; gpt-5.5 is refused on a ChatGPT account).
#[tokio::test]
#[ignore = "runs the real codex CLI; needs a signed-in codex"]
async fn real_codex_turn_through_the_host() {
    let model = std::env::var("GOAT2_E2E_CODEX_MODEL").unwrap_or_else(|_| "gpt-6.1-terra".into());
    let dir = tempfile::tempdir().unwrap();
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Codex,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(cfg, None)
        .await
        .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    let cwd = dir.path().join("work");
    std::fs::create_dir_all(&cwd).unwrap();
    ws.send(Message::text(json!({
        "type":"start_thread","reqId":"r1","clientRequestId":"real-1","kind":"user","title":"real codex",
        "modelSelection":{"instanceId":"codex","model":model},"runtimeMode":"full-access",
        "cwd":cwd,"text":"Reply with exactly the word pong and nothing else. Do not run any tools."
    }).to_string())).await.unwrap();
    let (result, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "r1"
    })
    .await;
    assert_eq!(result["ok"], true, "{result}");
    let thread_id = result["value"]["threadId"].as_str().unwrap().to_owned();
    ws.send(Message::text(
        json!({"type":"subscribe_thread","subId":"t","threadId":thread_id}).to_string(),
    ))
    .await
    .unwrap();
    let mut answer = None;
    let finished = tokio::time::timeout(Duration::from_secs(180), async {
        loop {
            let Some(Ok(Message::Text(text))) = ws.next().await else {
                panic!("socket closed");
            };
            let f: Value = serde_json::from_str(&text).unwrap();
            if f["type"] != "thread_event" {
                continue;
            }
            let line = &f["line"];
            if line["type"] == "item.completed" && line["item"]["type"] == "assistant_message" {
                answer = line["item"]["text"].as_str().map(str::to_owned);
            }
            if line["type"] == "run.finished" {
                return line.clone();
            }
        }
    })
    .await
    .expect("the real turn finished within 180 s");
    assert_eq!(finished["outcome"], "completed", "{finished}");
    let answer = answer.expect("an assistant answer was stored");
    assert!(answer.to_lowercase().contains("pong"), "answer: {answer}");
    ws.close(None).await.unwrap();
    running.shutdown().await;
}

/// The providers list through the real server with the real Codex probe: the codex row is ready,
/// signed in, with Codex's own models. Needs a signed-in codex; run with
/// `cargo test -p goat2-host --test end_to_end -- --ignored real_codex_provider`.
#[tokio::test]
#[ignore = "runs the real codex CLI probe; needs a signed-in codex"]
async fn real_codex_provider_row_through_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = HostConfig {
        data_dir: dir.path().to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Codex,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let running = goat2_host::server::start_with_engine(cfg, None)
        .await
        .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_providers","subId":"p"}).to_string(),
    ))
    .await
    .unwrap();
    let list = tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            let Some(Ok(Message::Text(text))) = ws.next().await else {
                panic!("socket closed");
            };
            let f: Value = serde_json::from_str(&text).unwrap();
            if f["type"] == "providers" {
                return f;
            }
        }
    })
    .await
    .expect("a providers frame within 90 s");
    let codex = list["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["instanceId"] == "codex")
        .cloned()
        .expect("a codex row");
    assert_eq!(codex["probe"]["status"], "ready", "{codex}");
    assert_eq!(codex["probe"]["installed"], true);
    assert!(
        !codex["probe"]["models"].as_array().unwrap().is_empty(),
        "{codex}"
    );
    ws.close(None).await.unwrap();
    running.shutdown().await;
}

/// Jun's Dev report ("The host did not send its provider list for the refresh."): the web port
/// reads the refresh answer as "the refreshed list is here", so a providers frame must reach the
/// subscription before the command_result.
#[tokio::test]
async fn a_refresh_sends_the_list_before_its_answer() {
    let dir = tempfile::tempdir().unwrap();
    let fake = FakeEngine::new(FakeScript::default());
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
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_providers","subId":"providers"}).to_string(),
    ))
    .await
    .unwrap();
    until(&mut ws, |f| f["type"] == "providers").await;
    for round in 0..5 {
        ws.send(Message::text(
            json!({"type":"refresh_providers","reqId":format!("rf{round}"),"clientRequestId":format!("rf{round}")})
                .to_string(),
        ))
        .await
        .unwrap();
        let (answer, before) = until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == format!("rf{round}")
        })
        .await;
        assert_eq!(answer["ok"], true, "{answer}");
        assert!(
            before
                .iter()
                .any(|f| f["type"] == "providers" && f["subId"] == "providers"),
            "round {round}: no providers frame before the answer"
        );
    }
    drop(running);
}

/// Gap G12 end to end: an answer streams, the person presses Stop, and a fresh subscribe (a reload)
/// gets the text streamed so far as a stored interrupted assistant message, with no live stream
/// left for it.
#[tokio::test]
async fn stop_then_reload_keeps_the_cut_off_answer() {
    let dir = tempfile::tempdir().unwrap();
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
    let ws_url = format!("{}?token=ui-secret", running.ready.ws_url);
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    ws.send(Message::text(json!({
        "type":"start_thread","reqId":"r1","clientRequestId":"c1","kind":"user","title":"count",
        "modelSelection":{"instanceId":"codex","model":"m"},"runtimeMode":"full-access","cwd":"/tmp","text":"count to 100"
    }).to_string())).await.unwrap();
    let (result, _) = until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "r1"
    })
    .await;
    assert_eq!(result["ok"], true, "{result}");
    let thread_id = result["value"]["threadId"].as_str().unwrap().to_owned();
    let tid = goat2_contracts::ThreadId::from(thread_id.as_str());
    ws.send(Message::text(
        json!({"type":"subscribe_thread","subId":"t","threadId":thread_id}).to_string(),
    ))
    .await
    .unwrap();
    until(&mut ws, |f| {
        f["type"] == "thread_caught_up" && f["subId"] == "t"
    })
    .await;
    while fake.active_turn(&tid).is_none() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // The answer streams "1" to "45", one delta each, and the subscriber sees all of it live.
    let item = goat2_contracts::ItemId::from("answer-1");
    let mut whole = String::new();
    for n in 1..=45 {
        let part = format!("{n}\n");
        whole.push_str(&part);
        assert!(fake.content_delta(
            &tid,
            item.clone(),
            goat2_contracts::ContentStreamKind::AssistantText,
            &part
        ));
    }
    // Appends may batch deltas: wait for the one that reaches the end of the text.
    until(&mut ws, |f| {
        f["type"] == "text_append"
            && f["itemId"] == "answer-1"
            && f["offset"].as_u64().unwrap() + f["text"].as_str().unwrap().len() as u64
                == whole.len() as u64
    })
    .await;

    ws.send(Message::text(
        json!({"type":"stop_thread","reqId":"s1","clientRequestId":"s1","threadId":thread_id})
            .to_string(),
    ))
    .await
    .unwrap();
    let (finished, before) = until(&mut ws, |f| {
        f["type"] == "thread_event" && f["line"]["type"] == "run.finished"
    })
    .await;
    assert_eq!(finished["line"]["outcome"], "interrupted", "{finished}");
    let cut = before
        .iter()
        .rev()
        .find(|f| f["type"] == "thread_event")
        .expect("a line before run.finished");
    assert_eq!(cut["line"]["type"], "item.completed", "{cut}");
    assert_eq!(cut["line"]["item"]["id"], "answer-1", "{cut}");

    // A reload: a fresh connection and subscription.
    let (mut reload, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    reload
        .send(Message::text(
            json!({"type":"subscribe_thread","subId":"reload","threadId":thread_id}).to_string(),
        ))
        .await
        .unwrap();
    let (_, mut frames) = until(&mut reload, |f| {
        f["type"] == "thread_caught_up" && f["subId"] == "reload"
    })
    .await;
    // Anything the host would still send for the item after catching up (a live stream replay).
    while let Ok(Some(Ok(msg))) =
        tokio::time::timeout(Duration::from_millis(300), reload.next()).await
    {
        if let Message::Text(text) = msg {
            frames.push(serde_json::from_str(&text).unwrap());
        }
    }
    // The subscription starts at the newest checkpoint; the UI reads the lines before it as a page.
    let first_seq = frames
        .iter()
        .find(|f| f["type"] == "thread_event")
        .and_then(|f| f["line"]["seq"].as_u64())
        .expect("a line on subscribe");
    reload
        .send(Message::text(
            json!({"type":"read_page","reqId":"p1","threadId":thread_id,"before":first_seq,"limit":500})
                .to_string(),
        ))
        .await
        .unwrap();
    let (page, _) = until(&mut reload, |f| f["type"] == "page" && f["reqId"] == "p1").await;
    let lines: Vec<&Value> = page["lines"]
        .as_array()
        .unwrap()
        .iter()
        .chain(
            frames
                .iter()
                .filter(|f| f["type"] == "thread_event")
                .map(|f| &f["line"]),
        )
        .collect();
    let stored: Vec<&&Value> = lines
        .iter()
        .filter(|l| l["type"] == "item.completed" && l["item"]["id"] == "answer-1")
        .collect();
    assert_eq!(stored.len(), 1, "{lines:#?}");
    let line = *stored[0];
    let parsed: goat2_contracts::ItemCompleted =
        serde_json::from_value(line.clone()).expect("item.completed line");
    assert_eq!(
        parsed.item.status,
        goat2_contracts::TurnItemStatus::Interrupted
    );
    assert!(
        matches!(&parsed.item.body,
            goat2_contracts::TurnItemBody::AssistantMessage { text, streaming: false, .. } if *text == whole),
        "{line}"
    );
    assert!(
        !frames
            .iter()
            .any(|f| f["type"] == "text_append" && f["itemId"] == "answer-1"),
        "no live stream for the stored item: {frames:#?}"
    );
    drop(running);
}

/// Every frame read so far, and the first one matching `pred`.
async fn until_all(
    ws: &mut impl Client,
    all: &mut Vec<Value>,
    pred: impl Fn(&Value) -> bool,
) -> Value {
    let (found, seen) = until(ws, pred).await;
    all.extend(seen);
    all.push(found.clone());
    found
}

/// An ACP agent relaunched on its resumed session numbers its turns from 1 again, so a later run
/// streams under an item id an earlier run used (owner P1, duplicate item ids across runs). Run 1
/// is cut off by Stop, run 2 completes, run 3 is still streaming: on one live subscription each
/// run's text starts fresh at offset 0 and holds only that run's text, and a reconnect's snapshot
/// and resync_item (live and reconnected) carry only run 3's text.
#[tokio::test]
async fn a_reused_item_id_streams_fresh_in_each_run() {
    use goat2_host::engine::{EngineEvent, TurnOutcome, fake::assistant_item};
    let dir = tempfile::tempdir().unwrap();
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
    let ws_url = format!("{}?token=ui-secret", running.ready.ws_url);
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    let mut all = Vec::new();
    ws.send(Message::text(json!({
        "type":"start_thread","reqId":"r1","clientRequestId":"c1","kind":"user","title":"reuse",
        "modelSelection":{"instanceId":"codex","model":"m"},"runtimeMode":"full-access","cwd":"/tmp","text":"one"
    }).to_string())).await.unwrap();
    let result = until_all(&mut ws, &mut all, |f| {
        f["type"] == "command_result" && f["reqId"] == "r1"
    })
    .await;
    let thread_id = result["value"]["threadId"].as_str().unwrap().to_owned();
    let tid = goat2_contracts::ThreadId::from(thread_id.as_str());
    ws.send(Message::text(
        json!({"type":"subscribe_thread","subId":"live","threadId":thread_id}).to_string(),
    ))
    .await
    .unwrap();
    until_all(&mut ws, &mut all, |f| {
        f["type"] == "thread_caught_up" && f["subId"] == "live"
    })
    .await;

    let reused = goat2_contracts::ItemId::from("acp-turn-s-1:assistant:1");
    let runs = ["ONE-a ONE-b", "TWO-a TWO-b", "THREE-a THREE-b"];
    for (n, text) in runs.iter().enumerate() {
        if n > 0 {
            let key = format!("send-{n}");
            ws.send(Message::text(
                json!({
                    "type":"send_input","reqId":key,"clientRequestId":key,"threadId":thread_id,
                    "text":"again","mode":"followup"
                })
                .to_string(),
            ))
            .await
            .unwrap();
        }
        while fake.active_turn(&tid).is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let turn = fake.active_turn(&tid).unwrap();
        let (head, tail) = text.split_at(text.find(' ').unwrap() + 1);
        for part in [head, tail] {
            assert!(fake.content_delta(
                &tid,
                reused.clone(),
                goat2_contracts::ContentStreamKind::AssistantText,
                part
            ));
        }
        // Appends may batch deltas: wait for the one that reaches the end of this run's text.
        until_all(&mut ws, &mut all, |f| {
            f["type"] == "text_append"
                && f["subId"] == "live"
                && f["itemId"] == reused.as_str()
                && f["offset"].as_u64().unwrap() + f["text"].as_str().unwrap().len() as u64
                    == text.len() as u64
                && f["text"].as_str().unwrap().ends_with(tail)
        })
        .await;
        match n {
            0 => {
                ws.send(Message::text(
                    json!({"type":"stop_thread","reqId":"s1","clientRequestId":"s1","threadId":thread_id})
                        .to_string(),
                ))
                .await
                .unwrap();
            }
            1 => {
                assert!(fake.emit(
                    &tid,
                    EngineEvent::ItemCompleted {
                        turn_id: turn.clone(),
                        item: Box::new(assistant_item(&tid, &reused, &turn, text)),
                        locator: None,
                    }
                ));
                assert!(fake.emit(
                    &tid,
                    EngineEvent::TurnFinished {
                        turn_id: turn,
                        outcome: TurnOutcome::Done,
                    }
                ));
            }
            _ => continue,
        }
        until_all(&mut ws, &mut all, |f| {
            f["type"] == "thread_event" && f["line"]["type"] == "run.finished"
        })
        .await;
    }

    // The live subscription: per run (counted by run.started lines), the item's appends rebuild
    // exactly that run's text from offset 0.
    let mut texts: Vec<String> = Vec::new();
    for f in all.iter().filter(|f| f["subId"] == "live") {
        if f["type"] == "thread_event" && f["line"]["type"] == "run.started" {
            texts.push(String::new());
        } else if f["type"] == "text_append" && f["itemId"] == reused.as_str() {
            let current = texts.last_mut().expect("an append inside a run");
            let offset = f["offset"].as_u64().unwrap() as usize;
            if f["replace"] == true {
                current.truncate(offset.min(current.len()));
            }
            assert_eq!(
                offset,
                current.len(),
                "append continues this run's text: {f}"
            );
            current.push_str(f["text"].as_str().unwrap());
        }
    }
    assert_eq!(texts, runs, "{all:#?}");

    // resync_item on the live subscription: run 3's text only.
    ws.send(Message::text(
        json!({"type":"resync_item","subId":"live","itemId":reused.as_str()}).to_string(),
    ))
    .await
    .unwrap();
    let (resync, _) = until(&mut ws, |f| {
        f["type"] == "text_append" && f["subId"] == "live" && f["replace"] == true
    })
    .await;
    assert_eq!(resync["text"], runs[2], "{resync}");
    assert_eq!(resync["offset"], 0, "{resync}");

    // A reconnect: the snapshot, then resync_item, carry only run 3's text.
    let (mut again, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    again
        .send(Message::text(
            json!({"type":"subscribe_thread","subId":"re","threadId":thread_id}).to_string(),
        ))
        .await
        .unwrap();
    let mut frames = Vec::new();
    until_all(&mut again, &mut frames, |f| {
        f["type"] == "thread_caught_up" && f["subId"] == "re"
    })
    .await;
    again
        .send(Message::text(
            json!({"type":"resync_item","subId":"re","itemId":reused.as_str()}).to_string(),
        ))
        .await
        .unwrap();
    // The snapshot (before or after thread_caught_up) and the resync answer: two whole appends.
    let appends = |frames: &[Value]| -> Vec<Value> {
        frames
            .iter()
            .filter(|f| f["type"] == "text_append" && f["itemId"] == reused.as_str())
            .cloned()
            .collect()
    };
    while appends(&frames).len() < 2 {
        let frame = next_json(&mut again).await;
        frames.push(frame);
    }
    for append in appends(&frames) {
        assert_eq!(append["subId"], "re", "{append}");
        assert_eq!(append["text"], runs[2], "{frames:#?}");
        assert_eq!(append["offset"], 0, "{append}");
        assert_eq!(append["replace"], true, "{append}");
    }
    drop(running);
}
