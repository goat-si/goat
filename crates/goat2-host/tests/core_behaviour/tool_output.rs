//! Tool output kept in the item's blob (owner 2026-12-01: 262/262 omitted outputs in Jun's Dev
//! showed "Output isn't available any more"). The fake engine cannot re-read items (read_item
//! unset = Unsupported, as every engine but Codex), so these reads come from the blob alone.

use super::*;
use goat2_contracts::{EngineItemLocator, ItemId, TurnItemBody};
use goat2_host::engine::{EngineEvent, fake::assistant_item};

const KNOWN: &str = "mcp-known-value-7f3a91";

fn tool_items(id: &ThreadId, turn: &str) -> Vec<goat2_contracts::TurnItem> {
    let mut command = assistant_item(id, &ItemId::new("cmd-1"), turn, "x");
    command.body = serde_json::from_value(serde_json::json!({
        "type": "command_execution", "input": "make",
        "output": format!("built\nAuthorization: Bearer abc.def.ghi\nheader={KNOWN}\n")
    }))
    .unwrap();
    let mut dynamic = assistant_item(id, &ItemId::new("dyn-1"), turn, "x");
    dynamic.body = serde_json::from_value(serde_json::json!({
        "type": "dynamic_tool", "toolName": "linear.search", "input": {"q": "bug"},
        "output": {"result": format!("ok {KNOWN}"), "password": "hunter2", "items": [1, 2]}
    }))
    .unwrap();
    vec![command, dynamic]
}

/// Emit both tool items on the thread's running turn, each with an engine locator the engine
/// cannot read, and wait until they are stored.
async fn emit_tools(t: &T, id: &ThreadId) {
    let turn = t.fake.active_turn(id).unwrap();
    for item in tool_items(id, &turn) {
        let native = item.id.to_string();
        assert!(t.fake.emit(
            id,
            EngineEvent::ItemCompleted {
                turn_id: turn.clone(),
                item: Box::new(item),
                locator: Some(EngineItemLocator {
                    turn_id: turn.clone(),
                    item_id: native,
                }),
            },
        ));
    }
    eventually("tool items stored", || count(t, id, "item.completed") >= 2).await;
}

async fn read(t: &T, id: &ThreadId, item: &str, key: &str) -> goat2_contracts::TurnItem {
    t.host
        .command(ClientFrame::GetTurnItem {
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: id.clone(),
            item_id: item.into(),
            run_id: None,
        })
        .await
        .unwrap_or_else(|e| panic!("{item}: {e:?}"))
        .turn_item
        .unwrap()
}

/// Both outputs read back, redacted (the shared ruleset and the live MCP value), with no engine.
async fn assert_kept(t: &T, id: &ThreadId, key: &str) {
    let command = read(t, id, "cmd-1", &format!("{key}-cmd")).await;
    assert!(
        matches!(&command.body,
            TurnItemBody::CommandExecution { output: Some(o), output_omitted: None, .. }
                if o == "built\nAuthorization: [REDACTED]\nheader=[REDACTED]\n"),
        "{:?}",
        command.body
    );
    let dynamic = read(t, id, "dyn-1", &format!("{key}-dyn")).await;
    let TurnItemBody::DynamicTool {
        output: Some(output),
        output_omitted: None,
        input,
        ..
    } = &dynamic.body
    else {
        panic!("{:?}", dynamic.body)
    };
    assert_eq!(
        output,
        &serde_json::json!({"result": "ok [REDACTED]", "password": "[REDACTED]", "items": [1, 2]})
    );
    assert_eq!(input, &serde_json::json!({"q": "bug"}));
}

/// Nothing secret, on the line or in a blob, on disk.
fn assert_no_secret_on_disk(path: &std::path::Path, id: &ThreadId) {
    let dir = path.join("threads").join(id.as_str());
    let mut files = vec![dir.join("goat.jsonl")];
    files.extend(
        std::fs::read_dir(dir.join("blobs"))
            .unwrap()
            .map(|e| e.unwrap().path()),
    );
    assert!(files.len() >= 3, "{files:?}");
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for secret in [KNOWN, "abc.def.ghi", "hunter2"] {
            assert!(!text.contains(secret), "{secret} in {file:?}");
        }
    }
}

#[tokio::test]
async fn kept_tool_output_is_read_after_the_session_ended() {
    let t = setup_with(manual(), |o| o.idle_stop = Duration::from_millis(150)).await;
    // A live MCP secret, as a session's resolved server headers register it.
    let _live = t.host.register_approval_value(KNOWN).unwrap();
    let id = start_user_thread(&t, "tool-out", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    emit_tools(&t, &id).await;
    t.fake.finish_turn(&id, "done");
    eventually("idle stop", || shut_down(&t, &id)).await;
    assert_kept(&t, &id, "ended").await;
    assert_no_secret_on_disk(t._dir.as_ref().unwrap().path(), &id);
}

#[test]
fn kept_tool_output_is_read_after_a_host_restart() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let id = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let live = t.host.register_approval_value(KNOWN).unwrap();
            let id = start_user_thread(&t, "tool-restart", Some("go")).await;
            eventually("running", || running(&t, &id)).await;
            emit_tools(&t, &id).await;
            drop(live);
            id
        })
    });
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
        assert_kept(&t, &id, "restarted").await;
    });
    assert_no_secret_on_disk(&path, &id);
}
