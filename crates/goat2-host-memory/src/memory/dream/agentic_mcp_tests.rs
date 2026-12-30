use super::*;
use crate::memory::dream::AgenticDreamBounds;
use goat2_contracts::{ApprovalOption, ProviderRequestKind, RequestId, TurnItem, TurnItemStatus};

fn approval_item(id: &str, kind: ProviderRequestKind, prompt: &str) -> TurnItem {
    let options = (kind == ProviderRequestKind::Permission).then(Vec::<ApprovalOption>::new);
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
        body: TurnItemBody::ApprovalRequest {
            request_id: RequestId::new("r1"),
            request_kind: kind,
            prompt: Some(prompt.to_owned()),
            reason: None,
            options,
            exact: false,
        },
    }
}

#[test]
fn permission_firewall_accepts_only_four_memory_mcp_tools() {
    let perm = |p: &str| approval_item("i1", ProviderRequestKind::Permission, p);
    let cmd = |p: &str| approval_item("i2", ProviderRequestKind::Command, p);

    for tool in [
        "mcp__goat__memory_read",
        "goat:memory_edit",
        "memory_edit",
        "mcp:goat:memory_search",
        "goat: memory_list",
    ] {
        assert!(
            is_allowed_dream_permission_request(&RequestKind::Approval, tool, Some(&perm(tool))),
            "allowed tool rejected: {tool}"
        );
    }
    for (summary, item) in [
        ("memory_delete", Some(perm("memory_delete"))),
        ("memory_patch", Some(perm("memory_patch"))),
        (
            "memory_edit: entities/goat.md",
            Some(perm("memory_edit: entities/goat.md")),
        ),
        ("bash: rm -rf /", Some(cmd("memory_read"))),
        (
            "mcp__goat__goat_call: terminal.write",
            Some(perm("mcp__goat__goat_call")),
        ),
        // Command requests are NEVER allowed even if their prompt mimics a memory tool name.
        (
            "mcp__goat__memory_read",
            Some(cmd("mcp__goat__memory_read")),
        ),
    ] {
        assert!(
            !is_allowed_dream_permission_request(&RequestKind::Approval, summary, item.as_ref()),
            "forbidden request allowed: {summary}"
        );
    }
    assert!(!is_allowed_dream_permission_request(
        &RequestKind::Question,
        "memory_read",
        None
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
    let post = |auth: Option<&str>, body: Value| {
        let mut req = client
            .post(&handle.endpoint.url)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(body.to_string());
        if let Some(tok) = auth {
            req = req.header("authorization", format!("Bearer {tok}"));
        }
        req.send()
    };

    let list_body = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}});
    assert_eq!(
        post(None, list_body.clone()).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        post(Some("wrong-token"), list_body).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    let tok = handle.endpoint.bearer_token.as_str();
    let list_resp = post(
        Some(tok),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
    )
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

    let edit_body = json!({
        "jsonrpc": "2.0", "id": 3, "method": "tools/call",
        "params": {
            "name": "memory_edit",
            "arguments": {
                "path": "entities/goat.md",
                "content": "# GOAT\n\n## Current\n- Uses Rust.\n- [2026-12-12] Uses pnpm for web.\n\n## History\n- [2026-11-01] Started.\n",
                "summary": "Added pnpm fact"
            }
        }
    });
    let edit_resp = post(Some(tok), edit_body).await.unwrap();
    assert_eq!(edit_resp.status(), StatusCode::OK);
    let edit_json: Value = edit_resp.json().await.unwrap();
    assert_ne!(edit_json["result"]["isError"], json!(true), "{edit_json}");

    let staged = sandbox.snapshot_staged_edits();
    let edit = staged
        .iter()
        .find(|e| e.path == "entities/goat.md")
        .expect("staged");
    assert!(edit.new_content.contains("Uses pnpm for web"));
}
