use super::*;
use crate::memory::dream::AgenticDreamBounds;
use goat2_contracts::{ApprovalOption, ProviderRequestKind, RequestId, TurnItem, TurnItemStatus};

fn test_turn_item(id: &str, body: TurnItemBody) -> TurnItem {
    TurnItem {
        id: goat2_contracts::ItemId::new(id),
        thread_id: ThreadId::new("dream-test"),
        run_id: None,
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 0,
        status: TurnItemStatus::Running,
        title: None,
        started_at: None,
        completed_at: None,
        updated_at: "2026-12-12T00:00:00Z".to_owned(),
        body,
    }
}

#[test]
fn permission_firewall_accepts_only_four_memory_mcp_tools() {
    let perm_item = |prompt: &str| {
        test_turn_item(
            "i1",
            TurnItemBody::ApprovalRequest {
                request_id: RequestId::new("r1"),
                request_kind: ProviderRequestKind::Permission,
                prompt: Some(prompt.to_owned()),
                reason: None,
                options: Some(Vec::<ApprovalOption>::new()),
                exact: false,
            },
        )
    };
    for forbidden in ["memory_delete", "memory_patch"] {
        assert!(!is_allowed_dream_permission_request(
            &RequestKind::Approval,
            forbidden,
            Some(&perm_item(forbidden))
        ));
    }
    let cmd_item = test_turn_item(
        "i2",
        TurnItemBody::ApprovalRequest {
            request_id: RequestId::new("r2"),
            request_kind: ProviderRequestKind::Command,
            prompt: Some("memory_read".to_owned()),
            reason: None,
            options: None,
            exact: false,
        },
    );

    assert!(is_allowed_dream_permission_request(
        &RequestKind::Approval,
        "mcp__goat__memory_read",
        Some(&perm_item("mcp__goat__memory_read"))
    ));
    assert!(is_allowed_dream_permission_request(
        &RequestKind::Approval,
        "goat:memory_edit",
        Some(&perm_item("goat:memory_edit"))
    ));
    assert!(!is_allowed_dream_permission_request(
        &RequestKind::Approval,
        "memory_edit: entities/goat.md",
        Some(&perm_item("memory_edit: entities/goat.md"))
    ));
    assert!(!is_allowed_dream_permission_request(
        &RequestKind::Approval,
        "bash: rm -rf /",
        Some(&cmd_item)
    ));
    assert!(!is_allowed_dream_permission_request(
        &RequestKind::Approval,
        "mcp__goat__goat_call: terminal.write",
        Some(&perm_item("mcp__goat__goat_call"))
    ));
    assert!(!is_allowed_dream_permission_request(
        &RequestKind::Question,
        "memory_read",
        None
    ));
    // Bare tool names and extra provider-prefixed forms are allowed on Permission / McpElicitation.
    assert!(is_allowed_dream_permission_request(
        &RequestKind::Approval,
        "memory_edit",
        Some(&perm_item("memory_edit"))
    ));
    assert!(is_allowed_dream_permission_request(
        &RequestKind::Approval,
        "mcp:goat:memory_search",
        Some(&perm_item("mcp:goat:memory_search"))
    ));
    assert!(is_allowed_dream_permission_request(
        &RequestKind::Approval,
        "goat: memory_list",
        Some(&perm_item("goat: memory_list"))
    ));
    // Command requests are NEVER allowed even if their prompt mimics a memory tool name.
    let cmd_spoof = test_turn_item(
        "i3",
        TurnItemBody::ApprovalRequest {
            request_id: RequestId::new("r3"),
            request_kind: ProviderRequestKind::Command,
            prompt: Some("mcp__goat__memory_read".to_owned()),
            reason: None,
            options: None,
            exact: false,
        },
    );
    assert!(!is_allowed_dream_permission_request(
        &RequestKind::Approval,
        "mcp__goat__memory_read",
        Some(&cmd_spoof)
    ));
}

#[tokio::test]
async fn ephemeral_mcp_server_enforces_bearer_auth_and_exposes_four_memory_tools() {
    let dir = tempfile::tempdir().unwrap();
    let svc = crate::memory::service::MemoryService::open(
        dir.path().to_path_buf(),
        "dev-mcp-test".to_owned(),
        true,
        false,
    )
    .unwrap();
    std::fs::create_dir_all(svc.memory_root().join("entities")).unwrap();
    std::fs::write(
        svc.memory_root().join("entities/goat.md"),
        "# GOAT\n\n## Current\n- Uses Rust.\n\n## History\n- [2026-11-01] Started.\n",
    )
    .unwrap();

    let bounds = AgenticDreamBounds::default();
    let sandbox = Arc::new(DreamMemorySandbox::new(svc, Vec::new(), &bounds));
    let handle = spawn_ephemeral_dream_mcp_server(Arc::clone(&sandbox))
        .await
        .unwrap();
    let client = reqwest::Client::new();

    let unauth = client
        .post(&handle.endpoint.url)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .body(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let wrong_auth = client
        .post(&handle.endpoint.url)
        .header("authorization", "Bearer wrong-token")
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .body(json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_auth.status(), StatusCode::UNAUTHORIZED);

    let list_resp = client
        .post(&handle.endpoint.url)
        .header(
            "authorization",
            format!("Bearer {}", handle.endpoint.bearer_token),
        )
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .body(json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}).to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_json: Value = list_resp.json().await.unwrap();
    let tool_names: Vec<&str> = list_json["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(
        tool_names,
        vec!["memory_list", "memory_read", "memory_search", "memory_edit"]
    );

    let edit_resp = client
        .post(&handle.endpoint.url)
        .header(
            "authorization",
            format!("Bearer {}", handle.endpoint.bearer_token),
        )
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "memory_edit",
                    "arguments": {
                        "path": "entities/goat.md",
                        "content": "# GOAT\n\n## Current\n- Uses Rust.\n- [2026-12-12] Uses pnpm for web.\n\n## History\n- [2026-11-01] Started.\n",
                        "summary": "Added pnpm fact"
                    }
                }
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(edit_resp.status(), StatusCode::OK);
    let edit_json: Value = edit_resp.json().await.unwrap();
    assert_ne!(edit_json["result"]["isError"], json!(true), "{edit_json}");

    let staged = sandbox.snapshot_staged_edits();
    let edit = staged
        .iter()
        .find(|e| e.path == "entities/goat.md")
        .expect("entities/goat.md must be staged");
    assert!(edit.new_content.contains("Uses pnpm for web"));
}
