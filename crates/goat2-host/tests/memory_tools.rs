//! End-to-end integration tests for GOAT 2's 7 MCP memory tools, aliases, server-side
//! `LaunchMemoryCeiling` / `ThreadKind` enforcement, thread-scope isolation, and all 9 UI wire
//! commands (`subscribe_memory` + 8 `memory_*` commands).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, HostFrame, MemoryAccessCeiling, MemoryScope, ModelSelection, ThreadId, ThreadKind,
};
use goat2_host::api::{
    Caller, McpHost, MemoryEditArgs, MemoryForgetArgs, MemoryReadArgs, MemoryRememberArgs,
    MemorySearchArgs, MemorySourceArgs, MemoryStatusArgs, SurfaceResult, WsHost,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::json;

async fn setup_host() -> (Host, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let store = Arc::new(store);
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = Host::open(opts, store, Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, fake, dir)
}

async fn start_thread(host: &Host, kind: ThreadKind, req_id: &str) -> ThreadId {
    let resp = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: req_id.into(),
            client_request_id: format!("start-{req_id}"),
            kind,
            title: Some(format!("thread-{req_id}")),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("start".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    resp.thread_id.expect("threadId")
}

async fn live_caller(host: &Host, fake: &FakeEngine, id: &ThreadId) -> Caller {
    let start = Instant::now();
    loop {
        if let Some(token) = fake.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if &thread_id == id => Some(mcp_token),
            _ => None,
        }) && let Some(grant) = host.mcp().grant(&token)
            && let Ok(caller) = host.mcp().caller(&grant).await
        {
            return caller;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "no live caller");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn mcp_memory_tools_full_lifecycle_and_optimistic_concurrency() {
    let (host, fake, _dir) = setup_host().await;
    let tid = start_thread(&host, ThreadKind::User, "u1").await;
    let caller = live_caller(&host, &fake, &tid).await;

    // 1. memory.remember (user scope) + replace via memoryId
    let SurfaceResult::Ok { value: rem1, .. } = host
        .mcp()
        .memory_remember(
            &caller,
            MemoryRememberArgs {
                scope: MemoryScope::User,
                text: "Always run Tier-2 Rust checks before pushing.".into(),
                memory_id: Some("pref-gate".into()),
                project_key: None,
                source_id: Some("msg-101".into()),
                provenance: None,
                client_request_id: None,
                category: None,
                subject: None,
                entity_kind: None,
                due: None,
                status: None,
            },
        )
        .await
    else {
        panic!("remember should succeed");
    };
    assert_eq!(rem1["memoryId"], "pref-gate");
    assert_eq!(rem1["path"], "MEMORY.md");
    assert_eq!(rem1["replaced"], false);

    let SurfaceResult::Ok { value: rem2, .. } = host
        .mcp()
        .memory_remember(
            &caller,
            MemoryRememberArgs {
                scope: MemoryScope::User,
                text: "Always run Tier-2 Rust checks and check zero .dSYM before pushing.".into(),
                memory_id: Some("pref-gate".into()),
                project_key: None,
                source_id: Some("msg-102".into()),
                provenance: None,
                client_request_id: None,
                category: None,
                subject: None,
                entity_kind: None,
                due: None,
                status: None,
            },
        )
        .await
    else {
        panic!("remember replace should succeed");
    };
    assert_eq!(rem2["replaced"], true);

    // 2. memory.read & memory.source
    let SurfaceResult::Ok { value: doc, .. } = host
        .mcp()
        .memory_read(
            &caller,
            MemoryReadArgs {
                path: "MEMORY.md".into(),
                include_history: Some(true),
            },
        )
        .await
    else {
        panic!("memory.read should succeed");
    };
    let rev1 = doc["revision"].as_str().unwrap().to_owned();
    assert!(doc["content"].as_str().unwrap().contains("zero .dSYM"));
    assert!(!doc["history"].as_array().unwrap().is_empty());

    let SurfaceResult::Ok { value: src, .. } = host
        .mcp()
        .memory_source(
            &caller,
            MemorySourceArgs {
                path: "MEMORY.md".into(),
            },
        )
        .await
    else {
        panic!("memory.source should succeed");
    };
    assert_eq!(src["path"], "MEMORY.md");
    assert!(
        src["sources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["sourceId"] == "msg-102"),
        "expected msg-102 in sources: {src}"
    );

    // 3. memory.edit optimistic concurrency -> memory_conflict with currentRevision/currentContent
    let SurfaceResult::Ok { value: edited, .. } = host
        .mcp()
        .memory_edit(
            &caller,
            MemoryEditArgs {
                path: "concepts/deployment.md".into(),
                content: "# Deployment\n\nBlue-green rollout.\n".into(),
                base_revision: None,
                allow_shrink: None,
                source_id: None,
                client_request_id: None,
            },
        )
        .await
    else {
        panic!("initial edit should succeed");
    };
    let rev_dep = edited["revision"].as_str().unwrap().to_owned();

    let SurfaceResult::Error { error: conflict } = host
        .mcp()
        .memory_edit(
            &caller,
            MemoryEditArgs {
                path: "concepts/deployment.md".into(),
                content: "# Deployment\n\nStale edit.\n".into(),
                base_revision: Some("sha256:0000000000000000".into()),
                allow_shrink: None,
                source_id: None,
                client_request_id: None,
            },
        )
        .await
    else {
        panic!("stale baseRevision must conflict");
    };
    assert_eq!(conflict.reason, "memory_conflict");
    let details = conflict.details.expect("conflict details");
    assert_eq!(details["currentRevision"], rev_dep);
    assert!(
        details["currentContent"]
            .as_str()
            .unwrap()
            .contains("Blue-green rollout")
    );
    let _ = rev1;

    // 4. memory.search (including Hangul particle query)
    let SurfaceResult::Ok { value: _, .. } = host
        .mcp()
        .memory_remember(
            &caller,
            MemoryRememberArgs {
                scope: MemoryScope::Project,
                text: "프로젝트 배포 체크리스트는 항상 mac-studio에서 확인한다.".into(),
                memory_id: Some("kr-1".into()),
                project_key: Some("goat-core".into()),
                source_id: None,
                provenance: None,
                client_request_id: None,
                category: None,
                subject: None,
                entity_kind: None,
                due: None,
                status: None,
            },
        )
        .await
    else {
        panic!("korean remember should succeed");
    };
    let SurfaceResult::Ok { value: found, .. } = host
        .mcp()
        .memory_search(
            &caller,
            MemorySearchArgs {
                query: "프로젝트에서 체크리스트를".into(),
                scope: Some(MemoryScope::Project),
                project_key: Some("goat-core".into()),
                thread_id: None,
                limit: Some(10),
                scope_environment_id: None,
            },
        )
        .await
    else {
        panic!("search should succeed");
    };
    assert!(
        found["hits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["path"] == "projects/goat-core.md"),
        "expected project hit: {found}"
    );

    // 5. memory.forget purges across files/history/index
    let SurfaceResult::Ok { value: forgot, .. } = host
        .mcp()
        .memory_forget(
            &caller,
            MemoryForgetArgs {
                memory_id: Some("pref-gate".into()),
                sentence: None,
                source_id: None,
                path: None,
                client_request_id: None,
            },
        )
        .await
    else {
        panic!("forget should succeed");
    };
    assert_eq!(forgot["noop"], false);

    let SurfaceResult::Ok { value: after, .. } = host
        .mcp()
        .memory_search(
            &caller,
            MemorySearchArgs {
                query: "zero .dSYM".into(),
                scope: None,
                project_key: None,
                thread_id: None,
                limit: Some(10),
                scope_environment_id: None,
            },
        )
        .await
    else {
        panic!("post-forget search should succeed");
    };
    assert!(after["hits"].as_array().unwrap().is_empty(), "{after}");

    // 6. memory.status
    let SurfaceResult::Ok { value: status, .. } =
        host.mcp().memory_status(&caller, MemoryStatusArgs {}).await
    else {
        panic!("memory.status should succeed");
    };
    assert_eq!(status["enabled"], true);
    assert_eq!(status["syncEnabled"], true);
    assert!(status["tombstoneCount"].as_u64().unwrap() >= 1);
}

#[tokio::test]
async fn server_side_ceilings_disabled_toggle_and_thread_isolation_enforced() {
    let (host, fake, _dir) = setup_host().await;
    let user_tid = start_thread(&host, ThreadKind::User, "user1").await;
    let user_caller = live_caller(&host, &fake, &user_tid).await;

    // User writes thread-private memory.
    let SurfaceResult::Ok { .. } = host
        .mcp()
        .memory_remember(
            &user_caller,
            MemoryRememberArgs {
                scope: MemoryScope::Thread,
                text: "Private scratch note for user1.".into(),
                memory_id: None,
                project_key: None,
                source_id: None,
                provenance: None,
                client_request_id: None,
                category: None,
                subject: None,
                entity_kind: None,
                due: None,
                status: None,
            },
        )
        .await
    else {
        panic!("user thread remember should succeed");
    };

    // Worker thread defaults to Read ceiling: can read/search/status, CANNOT edit/remember/forget.
    // Real threads: capability lookup fails closed for a thread id with no card.
    let worker_args: goat2_host::api::ThreadStartMcpInput = serde_json::from_value(json!({
        "clientRequestId": "worker-1",
        "title": "worker",
        "task": "read memory",
        "cwd": "/tmp",
    }))
    .unwrap();
    let worker_tid = match host.mcp().thread_start(&user_caller, worker_args).await {
        SurfaceResult::Ok { value, .. } => ThreadId::new(
            value["started"]["childThreadId"]
                .as_str()
                .unwrap()
                .to_owned(),
        ),
        other => panic!("thread_start failed: {other:?}"),
    };
    let worker_caller = Caller {
        thread_id: worker_tid,
        run_id: user_caller.run_id.clone(),
        process_generation: user_caller.process_generation,
        kind: ThreadKind::Worker,
    };
    assert!(matches!(
        host.mcp()
            .memory_status(&worker_caller, MemoryStatusArgs {})
            .await,
        SurfaceResult::Ok { .. }
    ));
    let SurfaceResult::Error { error: w_edit } = host
        .mcp()
        .memory_edit(
            &worker_caller,
            MemoryEditArgs {
                path: "concepts/worker-write.md".into(),
                content: "nope".into(),
                base_revision: None,
                allow_shrink: None,
                source_id: None,
                client_request_id: None,
            },
        )
        .await
    else {
        panic!("worker edit must be refused");
    };
    assert_eq!(w_edit.reason, "capability_denied");

    let SurfaceResult::Error { error: w_rem } = host
        .mcp()
        .memory_remember(
            &worker_caller,
            MemoryRememberArgs {
                scope: MemoryScope::User,
                text: "nope".into(),
                memory_id: None,
                project_key: None,
                source_id: None,
                provenance: None,
                client_request_id: None,
                category: None,
                subject: None,
                entity_kind: None,
                due: None,
                status: None,
            },
        )
        .await
    else {
        panic!("worker remember must be refused");
    };
    assert_eq!(w_rem.reason, "capability_denied");

    // Cross-thread private memory read, search, and forget denied; forgotten.jsonl unreadable via MCP.
    let SurfaceResult::Error { error: fg_read } = host
        .mcp()
        .memory_read(
            &user_caller,
            MemoryReadArgs {
                path: "forgotten.jsonl".into(),
                include_history: None,
            },
        )
        .await
    else {
        panic!("MCP read of forgotten.jsonl must be denied");
    };
    assert_eq!(fg_read.reason, "capability_denied");

    let other_user_caller = Caller {
        thread_id: start_thread(&host, ThreadKind::User, "other-user").await,
        run_id: user_caller.run_id.clone(),
        process_generation: user_caller.process_generation,
        kind: ThreadKind::User,
    };
    let SurfaceResult::Ok {
        value: cross_fg, ..
    } = host
        .mcp()
        .memory_forget(
            &other_user_caller,
            MemoryForgetArgs {
                memory_id: None,
                sentence: Some("Private scratch note for user1.".into()),
                source_id: None,
                path: None,
                client_request_id: None,
            },
        )
        .await
    else {
        panic!("thread-isolated forget should succeed as noop without touching other thread");
    };
    assert_eq!(cross_fg["noop"], true, "{cross_fg}");
    assert!(cross_fg["removedFiles"].as_array().unwrap().is_empty());
    // Original thread's private file is completely intact!
    let SurfaceResult::Ok {
        value: still_there, ..
    } = host
        .mcp()
        .memory_read(
            &user_caller,
            MemoryReadArgs {
                path: format!("threads/{}.md", user_tid.as_str()),
                include_history: None,
            },
        )
        .await
    else {
        panic!("original thread's private memory must remain intact");
    };
    assert!(
        still_there["content"]
            .as_str()
            .unwrap()
            .contains("Private scratch note for user1.")
    );

    let SurfaceResult::Error { error: x_read } = host
        .mcp()
        .memory_read(
            &worker_caller,
            MemoryReadArgs {
                path: format!("threads/{}.md", user_tid.as_str()),
                include_history: None,
            },
        )
        .await
    else {
        panic!("cross-thread memory read must be denied");
    };
    assert_eq!(x_read.reason, "capability_denied");

    let SurfaceResult::Ok {
        value: w_search, ..
    } = host
        .mcp()
        .memory_search(
            &worker_caller,
            MemorySearchArgs {
                query: "Private scratch note".into(),
                scope: None,
                project_key: None,
                thread_id: None,
                limit: Some(10),
                scope_environment_id: None,
            },
        )
        .await
    else {
        panic!("worker search should succeed without leaking other thread memory");
    };
    assert!(
        w_search["hits"].as_array().unwrap().is_empty(),
        "must not leak another thread's private memory: {w_search}"
    );

    // Explicit None ceiling denies even reads.
    host.memory()
        .set_thread_ceiling(worker_caller.thread_id.clone(), MemoryAccessCeiling::None)
        .await
        .unwrap();
    let SurfaceResult::Error { error: none_read } = host
        .mcp()
        .memory_status(&worker_caller, MemoryStatusArgs {})
        .await
    else {
        panic!("explicit None ceiling must refuse status");
    };
    assert_eq!(none_read.reason, "capability_denied");

    // Disabling memory in HostSettings refuses even User callers with `memory_disabled`.
    let disable: ClientFrame = serde_json::from_value(json!({
        "type": "update_settings",
        "reqId": "set-off",
        "clientRequestId": "set-off-1",
        "memoryEnabled": false
    }))
    .unwrap();
    host.command(disable).await.unwrap();

    let SurfaceResult::Error { error: off_err } = host
        .mcp()
        .memory_search(
            &user_caller,
            MemorySearchArgs {
                query: "anything".into(),
                scope: None,
                project_key: None,
                thread_id: None,
                limit: None,
                scope_environment_id: None,
            },
        )
        .await
    else {
        panic!("memory_enabled=false must return memory_disabled");
    };
    assert_eq!(off_err.reason, "memory_disabled");
}

#[tokio::test]
async fn ui_wire_commands_and_subscription_match_contract() {
    let (host, _fake, _dir) = setup_host().await;

    // 1. memory_write_file
    let written = host
        .command(ClientFrame::MemoryWriteFile {
            machine: None,
            req_id: "r1".into(),
            client_request_id: "c1".into(),
            path: "MEMORY.md".into(),
            content: "# Memory\n\n- UI editor test entry.\n".into(),
            base_revision: None,
            allow_shrink: None,
        })
        .await
        .unwrap();
    let rev = written.memory_edit.unwrap().revision;

    // 2. memory_list_files
    let listed = host
        .command(ClientFrame::MemoryListFiles {
            machine: None,
            req_id: "r2".into(),
            client_request_id: "c2".into(),
            prefix: None,
            include_conflicts: Some(true),
        })
        .await
        .unwrap();
    assert!(
        listed
            .memory_files
            .unwrap()
            .iter()
            .any(|f| f.path == "MEMORY.md")
    );

    // 3. memory_read_file
    let read = host
        .command(ClientFrame::MemoryReadFile {
            machine: None,
            req_id: "r3".into(),
            client_request_id: "c3".into(),
            path: "MEMORY.md".into(),
            include_history: Some(true),
        })
        .await
        .unwrap();
    let doc = read.memory_file.unwrap();
    assert_eq!(doc.revision, rev);
    assert!(doc.content.contains("UI editor test entry"));

    // 4. memory_search
    let searched = host
        .command(ClientFrame::MemorySearch {
            machine: None,
            req_id: "r4".into(),
            client_request_id: "c4".into(),
            query: "UI editor test".into(),
            scope: None,
            project_key: None,
            thread_id: None,
            limit: Some(5),
        })
        .await
        .unwrap();
    assert!(!searched.memory_search.unwrap().hits.is_empty());

    // 5. memory_sync_now
    let synced = host
        .command(ClientFrame::MemorySyncNow {
            machine: None,
            req_id: "r5".into(),
            client_request_id: "c5".into(),
            device_id: None,
        })
        .await
        .unwrap();
    assert!(synced.memory_status.unwrap().enabled);

    // 6. memory_compact
    let compacted = host
        .command(ClientFrame::MemoryCompact {
            machine: None,
            req_id: "r6".into(),
            client_request_id: "c6".into(),
        })
        .await
        .unwrap();
    assert!(compacted.memory_compact.is_some());

    // 7. memory_rebuild_index
    let rebuilt = host
        .command(ClientFrame::MemoryRebuildIndex {
            machine: None,
            req_id: "r7".into(),
            client_request_id: "c7".into(),
        })
        .await
        .unwrap();
    assert!(rebuilt.memory_rebuild_index.unwrap().indexed_files >= 1);

    // 8. memory_forget
    let forgot = host
        .command(ClientFrame::MemoryForget {
            machine: None,
            req_id: "r8".into(),
            client_request_id: "c8".into(),
            memory_id: None,
            sentence: Some("UI editor test entry".into()),
            source_id: None,
            path: None,
        })
        .await
        .unwrap();
    assert!(!forgot.memory_forget.unwrap().noop);

    // 9. subscribe_memory feed emits HostFrame::MemoryStatus
    let rx = host.watch_memory_status().expect("memory watch");
    let mut emitted = Vec::new();
    goat2_host::memory::commands::serve_memory_subscription(rx, "sub-mem-1".into(), |frame| {
        emitted.push(frame);
        false // stop after first frame
    })
    .await;
    assert_eq!(emitted.len(), 1);
    assert!(matches!(
        &emitted[0],
        HostFrame::MemoryStatus { sub_id, .. } if sub_id == "sub-mem-1"
    ));
}
