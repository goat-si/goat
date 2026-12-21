//! Remote host MCP parity Slice 2 over the real `/mesh/rpc` router: an agent reads a file and the
//! schedules of another machine with `host`, for a thread it did not launch there, while the owning
//! machine keeps it a full peer; a worker member is refused, and nothing is sent without `host`.

use goat2_host::api::McpHost;
use goat2_host_mcp_dispatch::HostMcp as _;
use serde_json::json;

use super::*;

/// A thread on `host` working in `cwd` (no turn started).
async fn idle_thread_in(host: &Host, key: &str, cwd: &std::path::Path) -> ThreadId {
    host.command(ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: format!("req-{key}"),
        client_request_id: key.to_owned(),
        kind: ThreadKind::User,
        title: Some(key.to_owned()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6.1-terra".into(),
            options: None,
        }),
        runtime_mode: Some(RuntimeMode::AutoAcceptEdits),
        cwd: Some(cwd.display().to_string()),
        text: None,
        mode: None,
        workspace_strategy: None,
        project_id: None,
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

#[tokio::test]
async fn agent_reads_another_machines_files_and_schedules_with_host() {
    let a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    let b = make_peer("peer-b", &["peer-a", "peer-b"], manual_script()).await;
    let dialer = LoopbackMeshDialer::new("peer-a", "peer-a");
    dialer.register("peer-b", "peer-b", b.streams.clone());
    a.host.set_peer_dialer(dialer);
    let dialer_b = LoopbackMeshDialer::new("peer-b", "peer-b");
    dialer_b.register("peer-a", "peer-a", a.streams.clone());
    b.host.set_peer_dialer(dialer_b);
    let (_, coord) = create_active_thread(
        &a.host,
        &a.fake,
        "surface-coord",
        "Coordinator",
        RuntimeMode::Auto,
    )
    .await;
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("note.txt"), "hello\n").unwrap();
    let other = idle_thread_in(&b.host, "surface-other", folder.path()).await;

    let read = json!({"threadId": other, "path": "note.txt", "host": "peer-b"});
    let answer = a
        .host
        .mcp()
        .surface_remote(&coord, "workspace.read", &read)
        .await;
    let value = unwrap_ok(answer.expect("routed to peer-b"));
    assert_eq!(value["contents"], "hello\n", "{value}");
    assert_eq!(value["host"], "peer-b", "{value}");
    let listed = a
        .host
        .mcp()
        .surface_remote(&coord, "schedule.list", &json!({"host": "peer-b"}))
        .await;
    assert_eq!(unwrap_ok(listed.expect("routed"))["tasks"], json!([]));
    // Without host the call is this machine's.
    let local = json!({"threadId": other, "path": "note.txt"});
    assert!(
        a.host
            .mcp()
            .surface_remote(&coord, "workspace.read", &local)
            .await
            .is_none()
    );

    // The owner narrows peer-a to a worker: only its own launches, no schedules.
    b.access.set_member_role("peer-a", PeerRole::Worker);
    let refused = a
        .host
        .mcp()
        .surface_remote(&coord, "workspace.read", &read)
        .await;
    assert_eq!(surface_error(refused.unwrap()).reason, "not_authorized");
    let refused = a
        .host
        .mcp()
        .surface_remote(&coord, "schedule.list", &json!({"host": "peer-b"}))
        .await;
    assert_eq!(surface_error(refused.unwrap()).reason, "not_authorized");
}
