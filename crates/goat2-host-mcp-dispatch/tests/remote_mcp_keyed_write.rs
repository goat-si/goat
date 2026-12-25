use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ClientFrame, ModelSelection, ProviderInstanceId, ThreadKind};
use goat2_host_core::api::WsHost as _;
use goat2_host_core::core::{Host, HostOptions};
use goat2_host_core::engine::fake::FakeEngine;
use goat2_host_core::stall::StallRecorder;
use goat2_host_core::store::LaneAStore;
use goat2_host_kit::auth::{RemoteExternalMcp, RemoteMcpScope};
use goat2_host_mcp::RemoteMcpDispatcher;
use goat2_host_testkit as _;
use serde_json::{Value, json};

fn open_test_host(dir: &std::path::Path) -> Host {
    let opts = HostOptions::new(
        dir.to_path_buf(),
        1,
        "test-ui-token".to_owned(),
        dir.to_string_lossy().into_owned(),
    )
    .with_peer_tools(Arc::new(goat2_host_mcp_dispatch::McpDispatch));
    let (store, _) = LaneAStore::open(dir).expect("open store");
    let fake = Arc::new(FakeEngine::new(Default::default()));
    Host::open(
        opts,
        Arc::new(store),
        fake,
        StallRecorder::open(dir).expect("stall recorder"),
    )
    .expect("open host")
}

async fn call_remote_tool(
    dispatcher: &RemoteMcpDispatcher,
    remote: RemoteExternalMcp,
    id: i64,
    path: &str,
    args: Value,
) -> (u16, Value, Value) {
    let body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": "goat_call",
            "arguments": {
                "path": path,
                "args": args
            }
        }
    }))
    .expect("serialize jsonrpc");
    let (status, resp) = dispatcher.dispatch_jsonrpc(remote, &body).await;
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let parsed = serde_json::from_str::<Value>(&text).unwrap_or(Value::Null);
    (status, resp, parsed)
}

#[tokio::test]
async fn remote_mcp_full_keyed_writes_preserve_scope_and_respect_disable() {
    let dir = tempfile::tempdir().expect("tempdir");
    let host = open_test_host(dir.path());

    // Create a real thread so keyed writes (`thread.send`, `thread.organize`) run through Host::fence.
    let thread_id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "req-start-1".into(),
            client_request_id: "start-rmcp-e2e-1".into(),
            kind: ThreadKind::User,
            title: Some("remote mcp e2e".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("fake"),
                model: "fake-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some(dir.path().to_string_lossy().into_owned()),
            text: Some("initial turn".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .expect("start thread")
        .thread_id
        .expect("thread id");

    // Wait for the initial fake run to settle so subsequent sends execute cleanly.
    tokio::time::timeout(Duration::from_secs(5), async {
        while host
            .store()
            .fold(&thread_id)
            .is_none_or(|f| f.counters.runs == 0 || f.active_run_id.is_some())
        {
            // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("initial run settled");

    // Enable Remote MCP on the host (loopback gateway URL avoids any external network traffic).
    let settings = host
        .remote_mcp_update_settings(json!({
            "enabled": true,
            "defaultScope": "mcp:full",
            "gatewayUrl": "http://127.0.0.1:9"
        }))
        .await
        .expect("enable remote mcp");
    assert_eq!(settings["enabled"], true);

    let dispatcher =
        RemoteMcpDispatcher::new(Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone())));
    let remote = RemoteExternalMcp {
        grant_id: "grt-full-e2e".to_owned(),
        scope: RemoteMcpScope::Full,
    };

    // 1. Keyed write: `thread.send` under `mcp:full` MUST pass `Host::fence` (NOT `token_revoked`).
    let (status, resp, send_out) = call_remote_tool(
        &dispatcher,
        remote.clone(),
        1,
        "thread.send",
        json!({
            "threadId": thread_id.as_str(),
            "text": "hello from remote mcp full",
            "clientRequestId": "rmcp-full-send-1"
        }),
    )
    .await;
    assert_eq!(status, 200, "unexpected HTTP status: {resp}");
    assert_ne!(
        resp["result"]["isError"],
        json!(true),
        "thread.send under mcp:full must succeed, got: {resp}"
    );
    assert_eq!(
        send_out["status"],
        json!("ok"),
        "expected status=ok: {send_out}"
    );
    assert!(
        send_out["value"]["messageId"].as_str().is_some(),
        "expected messageId in thread.send output: {send_out}"
    );

    // 2. Keyed write: `thread.organize` under `mcp:full` MUST also pass `Host::fence` and mutate state.
    let (status, resp, org_out) = call_remote_tool(
        &dispatcher,
        remote.clone(),
        2,
        "thread.organize",
        json!({
            "threadId": thread_id.as_str(),
            "action": "pin",
            "clientRequestId": "rmcp-full-org-1"
        }),
    )
    .await;
    assert_eq!(status, 200, "unexpected HTTP status: {resp}");
    assert_ne!(
        resp["result"]["isError"],
        json!(true),
        "thread.organize under mcp:full must succeed, got: {resp}"
    );
    assert_eq!(
        org_out["status"],
        json!("ok"),
        "expected status=ok: {org_out}"
    );
    assert!(
        host.store()
            .card(&thread_id)
            .expect("thread card exists")
            .pinned_at
            .is_some(),
        "thread.organize pin must have persisted on the host card"
    );

    // Remote MCP Connect uses the same outside-client policy and caller-scoped replay.
    let parent = goat2_contracts::ThreadId::new("remote-parent");
    let created = goat2_host_core::thread_actions::fallback_thread_created_from_card(
        &host.store().card(&thread_id).unwrap(),
    );
    host.store().create(&parent, created).unwrap();
    let move_under = json!({
        "threadId":thread_id,"action":"reparent","parentThreadId":parent,
        "clientRequestId":"rmcp-move"
    });
    let organize = async |scope, id, args| {
        let grant = RemoteExternalMcp {
            scope,
            ..remote.clone()
        };
        call_remote_tool(&dispatcher, grant, id, "thread.organize", args)
            .await
            .2
    };
    let denied = organize(RemoteMcpScope::Read, 5, move_under.clone()).await;
    assert_eq!(denied["error"]["reason"], "capability_denied", "{denied}");
    let first = organize(RemoteMcpScope::Full, 6, move_under.clone()).await;
    assert_eq!(first["status"], "ok", "{first}");
    assert_eq!(
        host.store()
            .card(&thread_id)
            .unwrap()
            .organized_parent_thread_id,
        Some(Some(parent))
    );
    let cleared = organize(
        RemoteMcpScope::Full,
        7,
        json!({
            "threadId":thread_id,"action":"unparent","clientRequestId":"rmcp-top"
        }),
    )
    .await;
    assert_eq!(cleared["status"], "ok", "{cleared}");
    let replay = organize(RemoteMcpScope::Full, 8, move_under).await;
    assert_eq!(
        replay["value"]["sequence"], first["value"]["sequence"],
        "{replay}"
    );
    assert_eq!(
        host.store()
            .card(&thread_id)
            .unwrap()
            .organized_parent_thread_id,
        Some(None)
    );

    // 2b. `goat_describe` over Remote MCP under `mcp:full` must mark non-outside-client tools unavailable.
    let desc_body = serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": 20,
        "method": "tools/call",
        "params": {
            "name": "goat_describe",
            "arguments": {
                "paths": [
                    "device.list",
                    "worktree.cleanup",
                    "schedule.create",
                    "workspace.write",
                    "thread.send",
                    "thread.read",
                    "project.list"
                ]
            }
        }
    }))
    .expect("serialize describe");
    let (desc_status, desc_resp) = dispatcher
        .dispatch_jsonrpc(remote.clone(), &desc_body)
        .await;
    assert_eq!(desc_status, 200);
    let desc_text = desc_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    let desc_val: Value = serde_json::from_str(desc_text).expect("parse describe payload");
    let entries = desc_val["value"]["entries"]
        .as_array()
        .expect("describe entries array");
    let avail = |p: &str| -> bool {
        entries
            .iter()
            .find(|e| e["path"].as_str() == Some(p))
            .and_then(|e| e["available"]["now"].as_bool())
            .unwrap_or_else(|| panic!("missing entry for {p} in {desc_val}"))
    };
    for blocked in [
        "device.list",
        "worktree.cleanup",
        "schedule.create",
        "workspace.write",
    ] {
        assert!(
            !avail(blocked),
            "{blocked} must be reported unavailable in goat_describe under mcp:full"
        );
    }
    for allowed in ["thread.send", "thread.read", "project.list"] {
        assert!(
            avail(allowed),
            "{allowed} must remain available in goat_describe under mcp:full"
        );
    }

    // 2c. Direct `tools/call` against non-outside-client tools under `mcp:full` MUST fail closed.
    for (idx, blocked_path) in [
        "device.list",
        "worktree.cleanup",
        "schedule.create",
        "workspace.write",
    ]
    .iter()
    .enumerate()
    {
        let (b_status, b_resp, b_out) = call_remote_tool(
            &dispatcher,
            remote.clone(),
            30 + idx as i64,
            blocked_path,
            json!({}),
        )
        .await;
        assert_eq!(b_status, 200);
        assert_eq!(
            b_resp["result"]["isError"],
            json!(true),
            "{blocked_path} must fail closed when invoked under mcp:full, got: {b_resp}"
        );
        assert_eq!(
            b_out["error"]["reason"],
            json!("thread_credential_required"),
            "{blocked_path} must fail closed with thread_credential_required under mcp:full, got: {b_out}"
        );
    }

    // 3. Disabling Remote MCP MUST still cause `Host::fence` to reject with `token_revoked`.
    let disabled = host
        .remote_mcp_update_settings(json!({ "enabled": false }))
        .await
        .expect("disable remote mcp");
    assert_eq!(disabled["enabled"], false);

    let (status, resp, revoked_send) = call_remote_tool(
        &dispatcher,
        remote.clone(),
        3,
        "thread.send",
        json!({
            "threadId": thread_id.as_str(),
            "text": "must fail after disable",
            "clientRequestId": "rmcp-full-send-revoked"
        }),
    )
    .await;
    assert_eq!(status, 200, "unexpected HTTP status: {resp}");
    assert_eq!(
        revoked_send["error"]["reason"],
        json!("token_revoked"),
        "thread.send after disabling Remote MCP must fail with token_revoked, got: {resp}"
    );

    let (status, resp, revoked_org) = call_remote_tool(
        &dispatcher,
        remote,
        4,
        "thread.organize",
        json!({
            "threadId": thread_id.as_str(),
            "action": "unpin",
            "clientRequestId": "rmcp-full-org-revoked"
        }),
    )
    .await;
    assert_eq!(status, 200, "unexpected HTTP status: {resp}");
    assert_eq!(
        revoked_org["error"]["reason"],
        json!("token_revoked"),
        "thread.organize after disabling Remote MCP must fail with token_revoked, got: {resp}"
    );
}

#[tokio::test]
async fn two_remote_mcp_grants_keep_their_external_jobs_apart() {
    let dir = tempfile::tempdir().expect("tempdir");
    let host = open_test_host(dir.path());
    host.remote_mcp_update_settings(json!({
        "enabled": true,
        "defaultScope": "mcp:full",
        "gatewayUrl": "http://127.0.0.1:9"
    }))
    .await
    .expect("enable remote mcp");
    let dispatcher =
        RemoteMcpDispatcher::new(Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone())));
    let call = async |grant: &str, scope, path: &str, args| {
        let remote = RemoteExternalMcp {
            grant_id: grant.to_owned(),
            scope,
        };
        call_remote_tool(&dispatcher, remote, 1, path, args).await.2
    };
    let new = json!({"title": "Release", "jobKey": "same", "clientRequestId": "c1"});
    let denied = call("grt-a", RemoteMcpScope::Read, "job.create", new.clone()).await;
    assert_eq!(denied["error"]["reason"], "capability_denied", "{denied}");
    let of_a = call("grt-a", RemoteMcpScope::Full, "job.create", new.clone()).await;
    let of_b = call("grt-b", RemoteMcpScope::Full, "job.create", new).await;
    let (a, b) = (&of_a["value"]["job"], &of_b["value"]["job"]);
    assert_eq!(a["title"], "Release", "{of_a}");
    assert_ne!(a["jobId"], b["jobId"]);
    assert_ne!(a["originClient"]["key"], b["originClient"]["key"]);
    assert_eq!(a["originClient"]["label"], "Remote MCP");
    assert!(!of_a.to_string().contains("grt-a"), "no grant id: {of_a}");
    let theirs = json!({"jobId": a["jobId"]});
    let refused = call("grt-b", RemoteMcpScope::Full, "job.read", theirs).await;
    assert_eq!(refused["error"]["reason"], "job_not_found", "{refused}");
    let listed = call("grt-b", RemoteMcpScope::Read, "job.list", json!({})).await;
    assert_eq!(listed["value"]["total"], 1, "{listed}");
    host.shutdown().await;
}
