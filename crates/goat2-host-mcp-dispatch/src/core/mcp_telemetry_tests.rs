//! Host-level MCP telemetry (PERF-P0-09): a fake engine session whose process group is a real
//! spawned tree, external servers configured through settings, and tool items from the engine; read
//! back through `WsHost::diagnostics_snapshot` (behind GET /diagnostics) and the
//! `host.diagnostics` MCP op.

use crate::HostMcp as _;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    FollowUpMode, InputMode, ItemId, McpServerInput, RunId, ThreadId, ThreadKind, TurnItem,
    TurnItemBody, TurnItemStatus,
};

use crate::api::{Caller, HostDiagnosticsArgs, McpHost, SurfaceResult, WsHost};
use crate::core::{Host, HostOptions};
use crate::diagnostics::mcp_telemetry::{ProcessTableStatus, RootStatus, read_process_table};
use crate::engine::EngineEvent;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

/// Kills the spawned process group when the test ends, also on a failed assertion.
struct GroupGuard(std::process::Child);

impl Drop for GroupGuard {
    fn drop(&mut self) {
        if let Ok(pgid) = libc::pid_t::try_from(self.0.id()) {
            // SAFETY: signals only the process group this test created.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
        let _ = self.0.wait();
    }
}

fn tool_item(id: &str, thread: &ThreadId, tool_name: &str) -> Box<TurnItem> {
    let now = crate::util::now_rfc3339();
    Box::new(TurnItem {
        id: ItemId::new(id),
        thread_id: thread.clone(),
        run_id: None,
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 1,
        status: TurnItemStatus::Completed,
        title: None,
        started_at: Some(now.clone()),
        completed_at: Some(now.clone()),
        updated_at: now,
        body: TurnItemBody::DynamicTool {
            tool_name: Some(tool_name.into()),
            input: serde_json::json!({}),
            output: None,
            output_omitted: None,
            tool_summary: None,
            output_meta: None,
        },
    })
}

#[tokio::test]
async fn diagnostics_show_a_sessions_servers_processes_and_calls() {
    use std::os::unix::process::CommandExt;

    // The engine's process tree: a real group leader running the configured server.
    let child = std::process::Command::new("sh")
        .args(["-c", "sleep 3602.75 & wait"])
        .process_group(0)
        .spawn()
        .expect("spawn sh");
    let guard = GroupGuard(child);
    let root_pid = guard.0.id();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let table = tokio::task::spawn_blocking(read_process_table)
                .await
                .unwrap();
            // The child must have exec'd the server (it matches the launch), not only forked.
            if table.status() == ProcessTableStatus::Ok
                && table.has_child_with_launch(root_pid, "sleep", &["3602.75".to_owned()])
            {
                break;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/mcp_telemetry_tests.rs
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the server process should appear");

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let thread_id = ThreadId::new("mcp-telemetry-thread");
    let card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    store
        .create(
            &thread_id,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "mcp telemetry".into(),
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
                engine: card.engine,
                follow_up_mode: FollowUpMode::Followup,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    fake.set_pgid(&thread_id, i32::try_from(root_pid).unwrap());
    let options = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    let host = Host::open(
        options,
        store,
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let mcp_store = host.mcp_state().mcp_servers().as_ref().unwrap();
    mcp_store
        .upsert(
            host.settings_store(),
            "sleeper",
            McpServerInput::Stdio {
                enabled: true,
                command: "sleep".into(),
                args: vec!["3602.75".into()],
                env: BTreeMap::new(),
            },
        )
        .unwrap();
    mcp_store
        .upsert(
            host.settings_store(),
            "remote",
            McpServerInput::Http {
                enabled: true,
                url: "https://mcp.example.invalid/mcp".into(),
                headers: BTreeMap::new(),
            },
        )
        .unwrap();

    host.command(goat2_contracts::ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "telemetry-send-1".into(),
        client_request_id: "telemetry-input-1".into(),
        thread_id: thread_id.clone(),
        text: "hello".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while fake.active_turn(&thread_id).is_none() {
            // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/mcp_telemetry_tests.rs
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the engine session should start a turn");

    let turn = fake.active_turn(&thread_id).unwrap();
    for (id, name) in [
        ("tool-1", "sleeper_goat.ping"),
        ("tool-1", "sleeper_goat.ping"), // the same item again: counted once
        ("tool-2", "mcp__goat__goat_call"),
        ("tool-3", "shell"),
    ] {
        assert!(fake.emit(
            &thread_id,
            EngineEvent::ItemCompleted {
                turn_id: turn.clone(),
                item: tool_item(id, &thread_id, name),
                locator: None,
            }
        ));
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let snap = host.mcp_telemetry_snapshot().await;
            if snap
                .servers
                .iter()
                .any(|s| s.name == "goat" && s.calls == 1)
            {
                break;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/mcp_telemetry_tests.rs
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the tool items should be counted");

    // The snapshot behind GET /diagnostics.
    let snapshot = WsHost::diagnostics_snapshot(&host, Default::default())
        .await
        .expect("diagnostics");
    let mcp = snapshot.mcp_servers.expect("mcp section");
    let server = |name: &str| {
        mcp.servers
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("{name} missing: {mcp:?}"))
            .clone()
    };
    let sleeper = server("sleeper");
    assert_eq!(sleeper.provider_name, "sleeper_goat");
    assert_eq!(sleeper.live_sessions, 1);
    assert_eq!(sleeper.process_count, 1, "{mcp:?}");
    assert!(sleeper.rss_bytes > 0);
    assert_eq!(sleeper.calls, 1);
    assert_eq!(sleeper.threads[0].thread_id, thread_id.as_str());
    assert!(sleeper.threads[0].live);
    assert_eq!(sleeper.threads[0].calls, 1);
    let remote = server("remote");
    assert_eq!(
        (remote.live_sessions, remote.process_count, remote.calls),
        (1, 0, 0)
    );
    assert_eq!(server("goat").calls, 1);
    let engine = mcp
        .engines
        .iter()
        .find(|e| e.thread_id == thread_id.as_str())
        .expect("engine row");
    assert_eq!(engine.root, RootStatus::Verified);
    assert_eq!(engine.root_pid, Some(root_pid));

    // The host.diagnostics MCP op returns the same section, and no launch argument.
    let caller = Caller {
        thread_id: thread_id.clone(),
        run_id: RunId::new("run-telemetry"),
        process_generation: 1,
        kind: ThreadKind::User,
    };
    let args: HostDiagnosticsArgs = serde_json::from_value(serde_json::json!({})).unwrap();
    let SurfaceResult::Ok { value, .. } =
        McpHost::mcp_host_diagnostics(host.mcp(), &caller, args).await
    else {
        panic!("host.diagnostics failed");
    };
    let servers = value["mcpServers"]["servers"].as_array().expect("servers");
    let sleeper = servers
        .iter()
        .find(|s| s["name"] == "sleeper")
        .expect("sleeper in host.diagnostics");
    assert_eq!(sleeper["calls"], 1);
    assert_eq!(sleeper["processCount"], 1);
    assert!(!value.to_string().contains("3602.75"));
    drop(guard);
}
