//! Layer 3 scoping tests for `McpSurface::mcp_task_list` (`tasks/list`), verifying strict
//! caller-thread ownership isolation, pagination, malformed cursor rejection, and outside-client
//! denial.

use crate::HostMcp as _;
use crate::api::{Caller, ErrorCode, McpHost, SurfaceResult, TaskListArgs, TaskReadArgs};
use crate::core::commands::{NewThread, create_thread};
use crate::core::mcp_ops::task_cancel_pending_start_tests::fixture;
use goat2_contracts::{
    EngineConfig, ItemId, ModelSelection, ParentRef, RunId, RuntimeMode, ThreadId, ThreadKind,
};

fn test_engine(cwd: &std::path::Path) -> EngineConfig {
    EngineConfig {
        additional_workspace_roots: None,
        interaction_mode: None,
        provider_instance_id: "codex".into(),
        model_selection: ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-5".into(),
            options: None,
        },
        runtime_mode: RuntimeMode::FullAccess,
        cwd: cwd.display().to_string(),
    }
}

#[tokio::test]
async fn mcp_task_list_scopes_strictly_to_caller_children_and_blocks_foreign_and_outside_clients() {
    let f = fixture(|_| {}).await;

    // Create a second child owned by `f.parent`.
    let child_a2 = create_thread(
        &f.host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            side_chat_of: None,
            title: "Child A2".into(),
            bot_id: None,
            parent: Some(ParentRef {
                thread_id: f.parent.clone(),
                by_item_id: ItemId::from("item_child_a2"),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            engine: test_engine(f.dir.path()),
            bot_work_kind: None,
        },
    )
    .unwrap()
    .id;

    // Create an unrelated foreign parent and its child.
    let foreign_parent = create_thread(
        &f.host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Foreign Parent".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: test_engine(f.dir.path()),
            bot_work_kind: None,
        },
    )
    .unwrap()
    .id;
    let foreign_child = create_thread(
        &f.host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            side_chat_of: None,
            title: "Foreign Child".into(),
            bot_id: None,
            parent: Some(ParentRef {
                thread_id: foreign_parent.clone(),
                by_item_id: ItemId::from("item_child_a2"),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            engine: test_engine(f.dir.path()),
            bot_work_kind: None,
        },
    )
    .unwrap()
    .id;

    // 1. Caller A sees ONLY its own two children (never foreign_parent, never foreign_child, never self).
    let SurfaceResult::Ok { value, .. } = f
        .host
        .mcp()
        .task_list(&f.caller, TaskListArgs::default())
        .await
    else {
        panic!("expected ok task_list");
    };
    let listed_ids: Vec<&str> = value["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["taskId"].as_str())
        .collect();
    assert_eq!(listed_ids.len(), 2, "unexpected tasks: {value}");
    assert!(listed_ids.contains(&f.child.as_str()));
    assert!(listed_ids.contains(&child_a2.as_str()));
    assert!(!listed_ids.contains(&foreign_child.as_str()));
    assert!(!listed_ids.contains(&foreign_parent.as_str()));
    assert!(!listed_ids.contains(&f.parent.as_str()));

    // 2. Deterministic cursor pagination with limit=1 yields both children without overlap.
    let SurfaceResult::Ok { value: p1, .. } = f
        .host
        .mcp()
        .task_list(
            &f.caller,
            TaskListArgs {
                cursor: None,
                limit: Some(1),
            },
        )
        .await
    else {
        panic!("expected page 1");
    };
    let id1 = p1["tasks"][0]["taskId"].as_str().unwrap().to_owned();
    let cursor = p1["nextCursor"].as_str().expect("nextCursor").to_owned();
    let SurfaceResult::Ok { value: p2, .. } = f
        .host
        .mcp()
        .task_list(
            &f.caller,
            TaskListArgs {
                cursor: Some(cursor),
                limit: Some(1),
            },
        )
        .await
    else {
        panic!("expected page 2");
    };
    let id2 = p2["tasks"][0]["taskId"].as_str().unwrap().to_owned();
    assert_ne!(id1, id2);
    assert!(p2.get("nextCursor").is_none());

    // 3. Malformed cursor fails closed with invalid_cursor (never falls back to page 1).
    let bad = f
        .host
        .mcp()
        .task_list(
            &f.caller,
            TaskListArgs {
                cursor: Some("not-a-valid-cursor".into()),
                limit: Some(10),
            },
        )
        .await;
    match bad {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::InvalidRequest);
            assert_eq!(error.reason, "invalid_cursor");
        }
        other => panic!("expected invalid_cursor error, got {other:?}"),
    }

    // 4. Caller A cannot read foreign_child via task_read.
    let read_foreign = f
        .host
        .mcp()
        .task_read(
            &f.caller,
            TaskReadArgs {
                task_id: foreign_child.clone(),
                host: None,
            },
        )
        .await;
    match read_foreign {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::PermissionDenied);
            assert_eq!(error.reason, "not_your_child");
        }
        other => panic!("expected not_your_child, got {other:?}"),
    }

    // 5. Outside-client caller is explicitly refused at Layer 3 (defense in depth).
    let outside_grant = crate::auth::ClientTokenGrant {
        token_id: "tok_layer3".into(),
        label: "Outside".into(),
        mode: crate::auth::ClientTokenMode::FullAccess,
        scopes: vec![crate::auth::SCOPE_ORCHESTRATION_READ.into()],
    };
    let outside_caller = Caller {
        process_generation: 0,
        thread_id: ThreadId::from("client:tok_layer3"),
        run_id: RunId::from("client:none"),
        kind: ThreadKind::User,
    };
    let denied = crate::auth::ACTIVE_OUTSIDE_CLIENT
        .scope(
            Some(outside_grant),
            f.host
                .mcp()
                .task_list(&outside_caller, TaskListArgs::default()),
        )
        .await;
    match denied {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::Unauthenticated);
            assert_eq!(error.reason, "thread_credential_required");
        }
        other => panic!("expected thread_credential_required, got {other:?}"),
    }
}
