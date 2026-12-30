// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use goat2_contracts::{EngineConfig, ItemId, ParentRef, ThreadCreated, ThreadId, ThreadKind};
use goat2_host::api::{McpHost, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::json;
use std::sync::Arc;

#[path = "support/start_thread.rs"]
mod start_thread;
#[path = "support/thread_created.rs"]
mod thread_created;
use start_thread::start_thread;
use thread_created::thread_created;

#[tokio::test]
async fn organize_checks_ownership_and_pins_child() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let (store, _) = LaneAStore::open(path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    let host = Host::open(
        HostOptions::new(
            path.to_path_buf(),
            1,
            "token".into(),
            path.display().to_string(),
        ),
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    let parent = host
        .command(start_thread(
            "start",
            json!({
                "title": "parent", "cwd": path.display().to_string(),
                "modelSelection": {"instanceId": "codex", "model": "test"}, "text": "go"
            }),
        ))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let caller = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let token = fake.calls().into_iter().find_map(|call| match call {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if thread_id == parent => Some(mcp_token),
                _ => None,
            });
            if let Some(grant) = token.as_deref().and_then(|token| host.mcp().grant(token))
                && let Ok(caller) = host.mcp().caller(&grant).await
            {
                break caller;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let engine: EngineConfig = serde_json::from_value(json!({"providerInstanceId":"codex","modelSelection":{"instanceId":"codex","model":"test"},"runtimeMode":"full-access","cwd":"/"})).unwrap();
    for (id, owned) in [("child", true), ("stranger", false)] {
        host.store()
            .create(
                &ThreadId::from(id),
                ThreadCreated {
                    kind: ThreadKind::Worker,
                    parent: owned.then(|| ParentRef {
                        thread_id: parent.clone(),
                        by_item_id: ItemId::from("item"),
                        wake_policy: Default::default(),
                    }),
                    engine: engine.clone(),
                    ..thread_created(id)
                },
            )
            .unwrap();
    }
    let input = |target: Option<&str>| {
        serde_json::from_value(match target {
            Some(id) => json!({"action":"pin","threadId":id,"clientRequestId":"key"}),
            None => json!({"action":"pin","clientRequestId":"key"}),
        })
        .unwrap()
    };
    assert!(
        host.mcp()
            .authorize_thread_organize(&caller, &input(None))
            .await
            .is_ok()
    );
    assert!(
        host.mcp()
            .authorize_thread_organize(&caller, &input(Some("child")))
            .await
            .is_ok()
    );
    assert_eq!(
        host.mcp()
            .authorize_thread_organize(&caller, &input(Some("stranger")))
            .await
            .unwrap_err()
            .reason,
        "not_your_child"
    );
    assert_eq!(
        host.mcp()
            .authorize_thread_organize(&caller, &input(Some("missing")))
            .await
            .unwrap_err()
            .reason,
        "thread_not_found"
    );
    // #7315: moving to a project, or out of one, follows the same ownership rule.
    for project in [json!("p"), json!(null)] {
        let input = serde_json::from_value(json!({
            "action": "set_project", "threadId": "stranger", "projectId": project, "clientRequestId": "move",
        }))
        .unwrap();
        let refused = host.mcp().authorize_thread_organize(&caller, &input).await;
        assert_eq!(refused.unwrap_err().reason, "not_your_child");
    }
    let result = host
        .mcp()
        .thread_organize(&caller, input(Some("child")))
        .await;
    assert!(result.is_ok(), "{result:?}");
    assert!(
        host.store()
            .card(&ThreadId::from("child"))
            .unwrap()
            .pinned_at
            .is_some()
    );
    host.shutdown().await;
}
