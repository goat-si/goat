use std::collections::BTreeSet;
use std::sync::Arc;

use goat2_contracts::{
    DecisionOption, EngineConfig, ItemId, LogEvent, ModelSelection, NotifyKind, ParentRef,
    ProjectId, RequestKind, RunId, RuntimeMode, ThreadId, ThreadKind, UserNotified,
};
use serde_json::json;

use crate::api::{
    Caller, DecisionRequestArgs, ErrorCode, McpHost, ReportOutcome, SurfaceResult, TaskCancelArgs,
    TaskReadArgs, ThreadLaunchArgs, ThreadListArgs, ThreadReadArgs, ThreadSearchArgs,
    ThreadSendArgs, ThreadUnwatchArgs,
};
use crate::core::commands::{NewThread, create_thread};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

fn make_host() -> (tempfile::TempDir, Host, ThreadId, Caller) {
    let dir = tempfile::tempdir().unwrap();
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, fake, stall).unwrap();
    let card = create_thread(
        &host,
        None,
        NewThread {
            project_id: Some(ProjectId::new("proj-alpha")),
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Parent thread".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::Auto,
                cwd: dir.path().display().to_string(),
            },
        },
    )
    .unwrap();
    let run_id = RunId::new("run_parent_1");
    host.runtime_update(&card.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(run_id.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let caller = Caller {
        process_generation: 1,
        thread_id: card.id.clone(),
        run_id,
        kind: ThreadKind::User,
    };
    (dir, host, card.id, caller)
}

fn make_child(
    host: &Host,
    dir: &tempfile::TempDir,
    parent_id: &ThreadId,
    title: &str,
    project_id: Option<ProjectId>,
) -> ThreadId {
    create_thread(
        host,
        None,
        NewThread {
            project_id,
            kind: ThreadKind::Worker,
            side_chat_of: None,
            title: title.into(),
            bot_id: None,
            parent: Some(ParentRef {
                thread_id: parent_id.clone(),
                by_item_id: ItemId::new("item_child"),
            }),
            launched_by: None,
            engine: EngineConfig {
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::Auto,
                cwd: dir.path().display().to_string(),
            },
        },
    )
    .unwrap()
    .id
}

fn make_top_level(
    host: &Host,
    dir: &tempfile::TempDir,
    title: &str,
    project_id: Option<ProjectId>,
) -> ThreadId {
    create_thread(
        host,
        None,
        NewThread {
            project_id,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: title.into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::Auto,
                cwd: dir.path().display().to_string(),
            },
        },
    )
    .unwrap()
    .id
}

#[tokio::test]
async fn thread_send_accepts_message_alias_and_returns_message_id_and_run_id() {
    let (dir, host, parent_id, caller) = make_host();
    let child_id = make_child(&host, &dir, &parent_id, "Worker A", None);

    let args: ThreadSendArgs = serde_json::from_value(json!({
        "threadId": child_id,
        "message": "Run tests via GOAT 1 alias",
        "clientRequestId": "send-alias-1"
    }))
    .expect("message alias should decode into ThreadSendArgs");
    assert_eq!(args.text, "Run tests via GOAT 1 alias");
    let serialized = serde_json::to_value(&args).unwrap();
    assert!(serialized.get("text").is_some());
    assert!(serialized.get("message").is_none());

    let SurfaceResult::Ok { value, .. } = host.thread_send(&caller, args).await else {
        panic!("thread_send failed");
    };
    assert_eq!(value["threadId"], child_id.as_str());
    assert_eq!(value["messageId"], value["inputId"]);
    assert_eq!(value["runId"], value["steeredInto"]);
    assert!(value["inputId"].is_string());

    host.shutdown().await;
}

#[tokio::test]
async fn thread_list_returns_both_threads_and_children_includes_launched_and_filters() {
    let (dir, host, parent_id, caller) = make_host();
    let child_id = make_child(&host, &dir, &parent_id, "Subagent Alpha", None);
    let alpha_peer = make_top_level(
        &host,
        &dir,
        "Checkout Bug Investigation",
        Some(ProjectId::new("proj-alpha")),
    );
    let beta_peer = make_top_level(
        &host,
        &dir,
        "Billing Cleanup",
        Some(ProjectId::new("proj-beta")),
    );

    // Launch a local top-level thread via thread.launch so it shows up in default thread.list.
    let launched_res = host
        .thread_launch(
            &caller,
            ThreadLaunchArgs {
                title: "Launched Local Thread".into(),
                host: None,
                project_id: None,
                cwd: Some(dir.path().display().to_string()),
                scratch: None,
                generate_title: None,
                model_selection: None,
                runtime_mode: None,
                workspace_strategy: None,
                message: None,
                notify_on_completion: None,
                report_delivery: None,
                client_request_id: Some("launch-local-1".into()),
            },
        )
        .await;
    let SurfaceResult::Ok {
        value: launched, ..
    } = launched_res
    else {
        panic!("thread_launch failed: {launched_res:?}");
    };
    let launched_id = launched["threadId"].as_str().unwrap().to_owned();

    // Default child-listing mode includes direct children AND locally launched threads, and returns both `children` and `threads`.
    let SurfaceResult::Ok {
        value: default_list,
        ..
    } = host.thread_list(&caller, ThreadListArgs::default()).await
    else {
        panic!("default thread_list failed");
    };
    assert_eq!(default_list["children"], default_list["threads"]);
    let default_ids: BTreeSet<String> = default_list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["threadId"].as_str().unwrap().to_owned())
        .collect();
    assert!(default_ids.contains(child_id.as_str()), "{default_ids:?}");
    assert!(default_ids.contains(&launched_id), "{default_ids:?}");
    assert!(!default_ids.contains(alpha_peer.as_str()));

    // Project-scoped filter with projectId excludes workers by default.
    let SurfaceResult::Ok {
        value: beta_list, ..
    } = host
        .thread_list(
            &caller,
            serde_json::from_value(json!({ "projectId": "proj-beta" })).unwrap(),
        )
        .await
    else {
        panic!("projectId thread_list failed");
    };
    let beta_ids: Vec<&str> = beta_list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["threadId"].as_str().unwrap())
        .collect();
    assert_eq!(beta_ids, vec![beta_peer.as_str()]);

    // allProjects + titleContains matches across projects case-insensitively.
    let SurfaceResult::Ok {
        value: search_list, ..
    } = host
        .thread_list(
            &caller,
            serde_json::from_value(json!({
                "allProjects": true,
                "titleContains": "checkout"
            }))
            .unwrap(),
        )
        .await
    else {
        panic!("allProjects + titleContains thread_list failed");
    };
    let found_ids: Vec<&str> = search_list["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["threadId"].as_str().unwrap())
        .collect();
    assert_eq!(found_ids, vec![alpha_peer.as_str()]);

    host.shutdown().await;
}

#[tokio::test]
async fn thread_read_supports_before_position_alias_tail_and_own_thread() {
    let (_dir, host, parent_id, caller) = make_host();
    for n in 1..=4 {
        host.append(
            &parent_id,
            vec![LogEvent::UserNotified(UserNotified {
                run_id: Some(caller.run_id.clone()),
                kind: NotifyKind::Ack,
                text: format!("note-{n}"),
                source: None,
            })],
        )
        .unwrap();
    }

    // Read own thread using `tail`.
    let args: ThreadReadArgs = serde_json::from_value(json!({
        "threadId": parent_id,
        "tail": 2
    }))
    .unwrap();
    let SurfaceResult::Ok { value: page1, .. } = host.thread_read(&caller, args).await else {
        panic!("own thread_read failed");
    };
    assert_eq!(page1["card"]["threadId"], parent_id.as_str());
    assert_eq!(page1["thread"], page1["card"]);
    let lines1 = page1["lines"].as_array().unwrap();
    assert_eq!(lines1.len(), 2);
    let first_seq = lines1[0]["seq"].as_u64().unwrap();

    // Read earlier page using GOAT 1 `beforePosition` alias.
    let args2: ThreadReadArgs = serde_json::from_value(json!({
        "threadId": parent_id,
        "beforePosition": first_seq,
        "limit": 2
    }))
    .unwrap();
    assert_eq!(args2.before, Some(first_seq));
    let SurfaceResult::Ok { value: page2, .. } = host.thread_read(&caller, args2).await else {
        panic!("beforePosition thread_read failed");
    };
    let lines2 = page2["lines"].as_array().unwrap();
    assert!(!lines2.is_empty());
    assert!(
        lines2
            .iter()
            .all(|l| l["seq"].as_u64().unwrap() < first_seq)
    );

    host.shutdown().await;
}

#[tokio::test]
async fn decision_request_creates_durable_decision_with_decision_request_target_path() {
    let (_dir, host, parent_id, caller) = make_host();
    let args = DecisionRequestArgs {
        title: "Ship release candidate?".into(),
        context: "All integration checks passed except one flaky timeout.".into(),
        options: vec![
            DecisionOption {
                id: "ship".into(),
                label: "Ship now".into(),
                consequence: "Cuts RC immediately.".into(),
            },
            DecisionOption {
                id: "hold".into(),
                label: "Hold".into(),
                consequence: String::new(),
            },
        ],
        recommended: Some("ship".into()),
        required_profile: Some("release-manager".into()),
        expires_at: None,
        client_request_id: Some("dec-rc-1".into()),
    };

    let SurfaceResult::NeedsHuman { handoff, .. } =
        host.decision_request(&caller, args.clone()).await
    else {
        panic!("decision_request must return NeedsHuman");
    };
    assert_eq!(handoff.target_path, "decision.request");
    assert_eq!(handoff.kind, "decision");
    assert_eq!(handoff.state, "open");

    let fold = host.inner.store.fold(&parent_id).unwrap();
    let open = fold
        .open_requests
        .iter()
        .find(|r| r.request_id.as_str() == handoff.handoff_id)
        .expect("durable decision request must be open in fold");
    assert_eq!(open.kind, RequestKind::Decision);
    assert!(
        open.context
            .as_deref()
            .unwrap_or("")
            .contains("release-manager")
    );

    // Idempotent replay with same key + different payload must fail with idempotency_mismatch.
    let mut mismatched = args.clone();
    mismatched.title = "Different decision title".into();
    let SurfaceResult::Error { error } = host.decision_request(&caller, mismatched).await else {
        panic!("reusing clientRequestId with different payload must conflict");
    };
    assert_eq!(error.code, ErrorCode::Conflict);
    assert_eq!(error.reason, "idempotency_mismatch");

    // Unknown recommended option id must be rejected.
    let mut bad_rec = args.clone();
    bad_rec.client_request_id = Some("dec-rc-bad-rec".into());
    bad_rec.recommended = Some("does-not-exist".into());
    let SurfaceResult::Error { error } = host.decision_request(&caller, bad_rec).await else {
        panic!("invalid recommended option must fail");
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);

    // Retry with same clientRequestId returns the same handoff idempotently.
    let SurfaceResult::NeedsHuman {
        handoff: retry_handoff,
        ..
    } = host.decision_request(&caller, args).await
    else {
        panic!("retry decision_request must return NeedsHuman");
    };
    assert_eq!(retry_handoff.handoff_id, handoff.handoff_id);

    host.shutdown().await;
}

#[tokio::test]
async fn task_read_and_task_cancel_operate_on_child_task() {
    let (dir, host, parent_id, caller) = make_host();
    let child_id = make_child(&host, &dir, &parent_id, "Bounded Task", None);
    host.runtime_update(&child_id, |rt| {
        rt.report = Some((ReportOutcome::Succeeded, "All checks green".into()));
    });

    let SurfaceResult::Ok {
        value: read_val, ..
    } = host
        .task_read(
            &caller,
            TaskReadArgs {
                task_id: child_id.clone(),
                host: None,
            },
        )
        .await
    else {
        panic!("task_read failed");
    };
    assert_eq!(read_val["taskId"], child_id.as_str());
    assert_eq!(read_val["threadId"], child_id.as_str());
    assert_eq!(read_val["card"]["threadId"], child_id.as_str());
    assert_eq!(read_val["result"]["outcome"], "succeeded");
    assert_eq!(read_val["result"]["summary"], "All checks green");

    let SurfaceResult::Ok {
        value: cancel_val, ..
    } = host
        .task_cancel(
            &caller,
            TaskCancelArgs {
                task_id: child_id.clone(),
                reason: Some("No longer needed".into()),
                client_request_id: Some("cancel-1".into()),
            },
        )
        .await
    else {
        panic!("task_cancel failed");
    };
    assert_eq!(cancel_val["taskId"], child_id.as_str());
    assert_eq!(cancel_val["cancelled"], true);
    assert_eq!(cancel_val["reason"], "No longer needed");

    host.shutdown().await;
}

#[tokio::test]
async fn thread_search_returns_matching_threads_and_rejects_blank_query() {
    let (dir, host, _parent_id, caller) = make_host();
    let match_id = make_top_level(
        &host,
        &dir,
        "Deploy Kubernetes cluster",
        Some(ProjectId::new("proj-infra")),
    );
    let _other_id = make_top_level(
        &host,
        &dir,
        "Refactor CSS layout",
        Some(ProjectId::new("proj-web")),
    );

    let SurfaceResult::Error { error } = host
        .thread_search(
            &caller,
            ThreadSearchArgs {
                query: "   ".into(),
                project_id: None,
                all_projects: None,
                limit: None,
                cursor: None,
            },
        )
        .await
    else {
        panic!("blank query should fail");
    };
    assert_eq!(error.code, ErrorCode::InvalidRequest);

    // Default search stays scoped to caller's project (parent has proj-alpha, not proj-infra).
    let SurfaceResult::Ok {
        value: scoped_default,
        ..
    } = host
        .thread_search(
            &caller,
            ThreadSearchArgs {
                query: "kubernetes".into(),
                project_id: None,
                all_projects: None,
                limit: Some(10),
                cursor: None,
            },
        )
        .await
    else {
        panic!("default scoped thread_search failed");
    };
    assert_eq!(scoped_default["total"], 0);

    // Explicit allProjects: true searches across all projects.
    let SurfaceResult::Ok {
        value: all_proj_res,
        ..
    } = host
        .thread_search(
            &caller,
            ThreadSearchArgs {
                query: "kubernetes".into(),
                project_id: None,
                all_projects: Some(true),
                limit: Some(10),
                cursor: None,
            },
        )
        .await
    else {
        panic!("allProjects thread_search failed");
    };
    assert_eq!(all_proj_res["total"], 1);

    let SurfaceResult::Ok { value, .. } = host
        .thread_search(
            &caller,
            ThreadSearchArgs {
                query: "kubernetes".into(),
                project_id: Some(ProjectId::new("proj-infra")),
                all_projects: None,
                limit: Some(10),
                cursor: None,
            },
        )
        .await
    else {
        panic!("thread_search failed");
    };
    assert_eq!(value["total"], 1);
    assert_eq!(value["hits"][0]["threadId"], match_id.as_str());
    assert_eq!(value["threads"][0]["threadId"], match_id.as_str());

    host.shutdown().await;
}

#[tokio::test]
async fn thread_unwatch_returns_honest_not_supported() {
    let (dir, host, parent_id, caller) = make_host();
    let child_id = make_child(&host, &dir, &parent_id, "Watched Child", None);

    for target in [&parent_id, &child_id] {
        let SurfaceResult::Error { error } = host
            .thread_unwatch(
                &caller,
                ThreadUnwatchArgs {
                    thread_id: target.clone(),
                    host: None,
                },
            )
            .await
        else {
            panic!("thread_unwatch must honestly return Unavailable/not_supported");
        };
        assert_eq!(error.code, ErrorCode::Unavailable);
        assert_eq!(error.reason, "not_supported");
    }

    host.shutdown().await;
}

#[test]
fn core_extra_catalog_entries_parse_and_match_struct_schemas() {
    let entries: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../../mcp/catalog/core_extra.json"))
            .expect("core_extra.json must be valid JSON array");
    assert_eq!(entries.len(), 5);

    fn check_fields<T: serde::de::DeserializeOwned + serde::Serialize>(e: &serde_json::Value) {
        let decoded: T = serde_json::from_value(e["examples"][0]["args"].clone())
            .unwrap_or_else(|err| panic!("{} example decode failed: {err}", e["path"]));
        let serialized = serde_json::to_value(decoded).unwrap();
        let actual: BTreeSet<_> = serialized.as_object().unwrap().keys().cloned().collect();
        let expected: BTreeSet<_> = e["inputSchema"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(actual, expected, "{}", e["path"]);
        let desc = e["description"].as_str().unwrap();
        assert!(
            desc.encode_utf16().count() <= 400,
            "{}: description too long",
            e["path"]
        );
    }

    for e in &entries {
        match e["path"].as_str().unwrap() {
            "decision.request" => check_fields::<DecisionRequestArgs>(e),
            "task.read" => check_fields::<TaskReadArgs>(e),
            "task.cancel" => check_fields::<TaskCancelArgs>(e),
            "thread.search" => check_fields::<ThreadSearchArgs>(e),
            "thread.unwatch" => check_fields::<ThreadUnwatchArgs>(e),
            other => panic!("unexpected path in core_extra.json: {other}"),
        }
    }
}
