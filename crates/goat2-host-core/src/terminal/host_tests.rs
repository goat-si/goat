//! Terminal tests that need the facade (a whole `Host`, core, the store, engines or `terminal::ws`),
//! split out of `terminal/tests.rs` when the rest moved to goat2-host-terminal (PART_HOT Wave 1c).
//! The helpers below are copies of the ones at the top of that file.

use std::time::Duration;

use serde_json::json;
use tokio::sync::broadcast;

use super::fake_core::{FakeCore, record};
use super::service::Subscription;
use super::*;

async fn next_event(events: &mut broadcast::Receiver<TerminalEvent>) -> TerminalEvent {
    tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .expect("event within 5 s")
        .expect("event")
}

async fn next_output(events: &mut broadcast::Receiver<TerminalEvent>) -> String {
    loop {
        if let TerminalEvent::Output { data, .. } = next_event(events).await {
            return String::from_utf8_lossy(&data).into_owned();
        }
    }
}

async fn until_exited(events: &mut broadcast::Receiver<TerminalEvent>) -> serde_json::Value {
    loop {
        if let TerminalEvent::Exited { reason, .. } = next_event(events).await {
            return reason;
        }
    }
}

/// Everything shown so far: the replay, then live output until `want` appears.
async fn shown_until(sub: &mut Subscription, want: &str) -> String {
    let mut shown = String::from_utf8_lossy(&sub.read.read.data).into_owned();
    while !shown.contains(want) {
        shown.push_str(&next_output(&mut sub.events).await);
    }
    shown
}

#[tokio::test]
async fn deleting_a_thread_via_host_closes_its_terminals_and_leaves_others_running() {
    use std::sync::Arc;

    use goat2_contracts::{ClientFrame, ModelSelection, ThreadKind};

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    let core = FakeCore::start(vec![]).await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.terminal_config = Some(TerminalConfig {
        data_dir: dir.path().to_path_buf(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let start_thread = |key: &str| {
        let host = host.clone();
        let key = key.to_string();
        async move {
            host.command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: format!("r-{key}"),
                client_request_id: key.clone(),
                kind: ThreadKind::User,
                title: Some(key),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "test-model".into(),
                    options: None,
                }),
                runtime_mode: None,
                cwd: Some("/tmp".into()),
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
    };

    let doomed = start_thread("doomed").await;
    let kept = start_thread("kept").await;
    let terminals = host.terminals().unwrap();

    let t_live_1 = terminals
        .open(doomed.as_str(), "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    let t_live_2 = terminals
        .open(doomed.as_str(), "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    let t_ended = terminals
        .open(doomed.as_str(), "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    let mut doomed_sub = terminals
        .subscribe(&t_live_1.address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    core.finish(&t_ended.address, "exited", Some(0));
    core.close_streams(
        &t_ended.address,
        json!({"reason": "exited", "exit_code": 0}),
    );

    let t_kept = terminals
        .open(kept.as_str(), "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    let mut kept_sub = terminals
        .subscribe(&t_kept.address, None, 1 << 20, 80, 24)
        .await
        .unwrap();
    shown_until(&mut kept_sub, "PAINT").await;

    assert_eq!(terminals.list(doomed.as_str()).await.unwrap().len(), 3);
    assert_eq!(terminals.list(kept.as_str()).await.unwrap().len(), 1);

    host.delete_thread(&doomed).await.unwrap();

    // Zero leaked sessions for the deleted thread (cleanup runs asynchronously off command_lock).
    assert_eq!(
        until_exited(&mut doomed_sub.events).await["reason"],
        "killed"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while !terminals.list(doomed.as_str()).await.unwrap().is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for deleted thread terminals to close"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let log = core.log();
    assert!(
        log.contains(&format!("kill {}", t_live_1.address)),
        "{log:?}"
    );
    assert!(log.contains(&format!("rm {}", t_live_1.address)), "{log:?}");
    assert!(
        log.contains(&format!("kill {}", t_live_2.address)),
        "{log:?}"
    );
    assert!(log.contains(&format!("rm {}", t_live_2.address)), "{log:?}");
    assert!(log.contains(&format!("rm {}", t_ended.address)), "{log:?}");

    // The other thread's terminal keeps running and accepts input.
    let kept_list = terminals.list(kept.as_str()).await.unwrap();
    assert_eq!(kept_list.len(), 1);
    assert_eq!(kept_list[0].address, t_kept.address);
    assert!(kept_list[0].live);
    terminals.write(&t_kept.address, b"ok\r").await.unwrap();
    assert_eq!(next_output(&mut kept_sub.events).await, "echo:ok\r");

    host.shutdown().await;
}

#[tokio::test]
async fn archiving_a_thread_via_host_closes_its_terminals_and_leaves_others_running() {
    use std::sync::Arc;

    use goat2_contracts::{ClientFrame, ModelSelection, ThreadKind};

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    let core = FakeCore::start(vec![]).await;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.archive_teardown_grace = Duration::ZERO;
    opts.terminal_config = Some(TerminalConfig {
        data_dir: dir.path().to_path_buf(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let start_thread = |key: &str| {
        let host = host.clone();
        let key = key.to_string();
        async move {
            host.command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: format!("r-{key}"),
                client_request_id: key.clone(),
                kind: ThreadKind::User,
                title: Some(key),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "test-model".into(),
                    options: None,
                }),
                runtime_mode: None,
                cwd: Some("/tmp".into()),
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
    };

    let archived = start_thread("to-archive").await;
    let kept = start_thread("kept-active").await;
    let terminals = host.terminals().unwrap();

    let t_arch = terminals
        .open(archived.as_str(), "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    let t_kept = terminals
        .open(kept.as_str(), "/tmp", vec![], 80, 24)
        .await
        .unwrap();

    assert_eq!(terminals.list(archived.as_str()).await.unwrap().len(), 1);
    assert_eq!(terminals.list(kept.as_str()).await.unwrap().len(), 1);

    host.command(ClientFrame::ArchiveThread {
        req_id: "r-archive".into(),
        client_request_id: "c-archive".into(),
        thread_id: archived.clone(),
        archived: true,
        machine: None,
    })
    .await
    .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while !terminals.list(archived.as_str()).await.unwrap().is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for archived thread terminals to close"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let log = core.log();
    assert!(log.contains(&format!("kill {}", t_arch.address)), "{log:?}");
    assert!(log.contains(&format!("rm {}", t_arch.address)), "{log:?}");

    let kept_list = terminals.list(kept.as_str()).await.unwrap();
    assert_eq!(kept_list.len(), 1);
    assert_eq!(kept_list[0].address, t_kept.address);
    assert!(kept_list[0].live);

    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn wedged_terminal_daemon_never_blocks_archive_or_delete_or_following_commands() {
    use std::sync::Arc;

    use goat2_contracts::{ClientFrame, ModelSelection, ThreadKind};
    use tokio::net::UnixListener;

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    // Short path under /tmp: a long $TMPDIR exceeds the Unix socket path limit (SUN_LEN).
    let dir = tempfile::Builder::new()
        .prefix("hcw")
        .tempdir_in("/tmp")
        .unwrap();
    let sock = dir.path().join("wedged-hc.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    // Accept every connection and hold it open without ever sending a hello reply.
    let accept_task = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });

    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.archive_teardown_grace = Duration::ZERO;
    opts.terminal_config = Some(TerminalConfig {
        data_dir: dir.path().to_path_buf(),
        socket: sock,
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let start_thread = |key: &str| {
        let host = host.clone();
        let key = key.to_string();
        async move {
            host.command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: format!("r-{key}"),
                client_request_id: key.clone(),
                kind: ThreadKind::User,
                title: Some(key),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "test-model".into(),
                    options: None,
                }),
                runtime_mode: None,
                cwd: Some("/tmp".into()),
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
    };

    let t_archive = start_thread("wedged-archive").await;
    let t_delete = start_thread("wedged-delete").await;
    let t_follow = start_thread("wedged-follow").await;

    // All three commands must complete promptly (< 1 s) even though the daemon never replies.
    tokio::time::timeout(
        Duration::from_secs(1),
        host.command(ClientFrame::ArchiveThread {
            req_id: "r-w-arch".into(),
            client_request_id: "c-w-arch".into(),
            thread_id: t_archive,
            archived: true,
            machine: None,
        }),
    )
    .await
    .expect("archive_thread must not block on wedged terminal daemon")
    .unwrap();

    tokio::time::timeout(
        Duration::from_secs(1),
        host.command(ClientFrame::RenameThread {
            machine: None,
            req_id: "r-w-rename".into(),
            client_request_id: "c-w-rename".into(),
            thread_id: t_follow,
            title: "still responsive".into(),
        }),
    )
    .await
    .expect("following locked command must complete immediately")
    .unwrap();

    tokio::time::timeout(
        Duration::from_secs(1),
        host.command(ClientFrame::DeleteThread {
            req_id: "r-w-del".into(),
            client_request_id: "c-w-del".into(),
            thread_id: t_delete,
            machine: None,
        }),
    )
    .await
    .expect("delete_thread must not block on wedged terminal daemon")
    .unwrap();

    host.shutdown().await;
    accept_task.abort();
}

#[tokio::test]
async fn host_startup_reaps_orphan_terminals_and_preserves_active_and_foreign_terminals() {
    use std::sync::Arc;

    use goat2_contracts::{
        EngineConfig, FollowUpMode, LogEvent, ThreadChanged, ThreadCreated, ThreadId, ThreadKind,
    };

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().to_path_buf();
    let data_label = data.display().to_string();

    let live_wt = data.join("worktrees").join("live-wt");
    let gone_wt = data.join("worktrees").join("gone-wt");
    std::fs::create_dir_all(&live_wt).unwrap();

    // Populate store before Host::start: one active thread and one archived thread.
    let (store, _) = LaneAStore::open(&data).unwrap();
    let engine: EngineConfig = serde_json::from_value(json!({
        "providerInstanceId": "codex",
        "modelSelection": {"instanceId": "codex", "model": "test"},
        "runtimeMode": "full-access",
        "cwd": "/tmp"
    }))
    .unwrap();
    for tid in ["thr_active", "thr_archived"] {
        store
            .create(
                &ThreadId::from(tid),
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: tid.into(),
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
                    engine: engine.clone(),
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
    }
    store
        .append(
            &ThreadId::from("thr_archived"),
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                archived_at: Some(Some("2026-12-01T00:00:00Z".into())),
                ..Default::default()
            }))],
        )
        .unwrap();

    // Seed FakeCore with orphaned, active, and foreign terminals before Host::start.
    let rec = |addr: &str, labels: serde_json::Value, state: &str, cwd: &str| {
        let mut r = record(addr, labels, state);
        r["cwd"] = json!(cwd);
        r
    };
    let preload = vec![
        // t1: deleted thread (live) -> REAP
        rec(
            "t1",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_deleted"}),
            "live",
            "/tmp",
        ),
        // t2: deleted thread (finished) -> REAP
        rec(
            "t2",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_deleted"}),
            "finished",
            "/tmp",
        ),
        // t3: archived thread (live) -> REAP
        rec(
            "t3",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_archived"}),
            "live",
            "/tmp",
        ),
        // t4: active thread whose managed worktree under <data>/worktrees/ is gone -> REAP
        rec(
            "t4",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_active"}),
            "live",
            &gone_wt.display().to_string(),
        ),
        // t5: active thread in existing managed worktree -> KEEP
        rec(
            "t5",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_active"}),
            "live",
            &live_wt.display().to_string(),
        ),
        // t6: active thread finished terminal -> KEEP
        rec(
            "t6",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_active"}),
            "finished",
            "/tmp",
        ),
        // t7: unlabelled user terminal in gone_wt -> KEEP (never kill foreign terminals)
        rec("t7", json!({}), "live", &gone_wt.display().to_string()),
        // t8: another host's terminal claiming thr_deleted -> KEEP
        rec(
            "t8",
            json!({LABEL_DATA: "/another/host/data", LABEL_THREAD: "thr_deleted"}),
            "live",
            "/tmp",
        ),
    ];
    let core = FakeCore::start(preload).await;

    let mut opts = HostOptions::new(data.clone(), 1, "token".into(), "/tmp".into());
    opts.terminal_config = Some(TerminalConfig {
        data_dir: data.clone(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    // Poll (bounded, 10s for loaded CI/Dev gates) until startup orphan sweep removes t1..t4.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let log = core.log();
        let all_reaped = ["rm t1", "rm t2", "rm t3", "rm t4"]
            .iter()
            .all(|entry| log.iter().any(|l| l == entry));
        if all_reaped {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for startup orphan terminal reaping; log={log:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let log = core.log();
    for addr in ["t1", "t3", "t4"] {
        assert!(log.contains(&format!("kill {addr}")), "{log:?}");
        assert!(log.contains(&format!("rm {addr}")), "{log:?}");
    }
    assert!(!log.contains(&"kill t2".to_string()), "{log:?}");
    assert!(log.contains(&"rm t2".to_string()), "{log:?}");

    for keep in ["t5", "t6", "t7", "t8"] {
        assert!(!log.contains(&format!("kill {keep}")), "{log:?}");
        assert!(!log.contains(&format!("rm {keep}")), "{log:?}");
    }

    let active_left = host.terminals().unwrap().list("thr_active").await.unwrap();
    let addrs: Vec<&str> = active_left.iter().map(|t| t.address.as_str()).collect();
    assert_eq!(addrs, vec!["t5", "t6"]);

    host.shutdown().await;

    // Also verify persisted terminal-sessions.json triggers startup reaping even when zero
    // threads remain in the store (e.g. crash after deleting the last thread) and removes stale
    // session metadata cleanly once all orphans are reaped.
    let dir2 = tempfile::tempdir().unwrap();
    let data2 = dir2.path().to_path_buf();
    let core2 = FakeCore::start(vec![]).await;
    let cfg2 = TerminalConfig {
        data_dir: data2.clone(),
        socket: core2.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    };
    let svc_before_crash = TerminalService::new(cfg2.clone());
    let leaked = svc_before_crash
        .open("thr_gone_last", "/tmp", vec![], 80, 24)
        .await
        .unwrap();
    assert!(svc_before_crash.has_persisted_sessions());
    drop(svc_before_crash);

    let (store2, _) = LaneAStore::open(&data2).unwrap();
    let mut opts2 = HostOptions::new(data2.clone(), 2, "token".into(), "/tmp".into());
    opts2.terminal_config = Some(cfg2);
    let host2 = Host::open(
        opts2,
        Arc::new(store2),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data2).unwrap(),
    )
    .unwrap();
    host2.start(&[]).await.unwrap();

    // FakeCore logs rm before replying. The host forgets the session only after the reply.
    let removed = format!("rm {}", leaked.address);
    let sessions = data2.join("terminal-sessions.json");
    let deadline2 = tokio::time::Instant::now() + Duration::from_secs(10);
    while !core2.log().contains(&removed) || sessions.exists() {
        assert!(
            tokio::time::Instant::now() < deadline2,
            "timed out waiting for persisted-session startup reap; file exists={}, log={:?}",
            sessions.exists(),
            core2.log()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(core2.log().contains(&format!("kill {}", leaked.address)));
    assert!(!host2.terminals().unwrap().has_persisted_sessions());
    assert!(!sessions.exists());

    host2.shutdown().await;
}

#[tokio::test]
async fn host_startup_preserves_terminals_for_unindexed_or_corrupt_thread_folders() {
    use std::sync::Arc;

    use crate::api::WsHost;
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::{LaneAStore, ThreadStore};

    // Case 1: A thread folder exists on disk with corrupt/unindexed log so `store.card(...)` is
    // None AND `store.index_complete()` is false. Startup sweep must fail safe and keep both the
    // unindexed thread's terminal AND any other missing-from-index thread's terminal untouched.
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().to_path_buf();
    let data_label = data.display().to_string();

    let corrupt_dir = data.join("threads").join("thr_corrupt");
    std::fs::create_dir_all(&corrupt_dir).unwrap();
    std::fs::write(corrupt_dir.join("log.jsonl"), b"{not valid json\n").unwrap();

    // Force a clean rebuild so `store.index_complete()` reflects the unindexed corrupt folder.
    let (store, report) = LaneAStore::open(&data).unwrap();
    assert!(
        !report.unindexed.is_empty(),
        "expected corrupt thread folder in report.unindexed"
    );
    assert!(
        !store.index_complete(),
        "expected store.index_complete() == false when an unindexed folder exists"
    );
    assert!(
        store
            .card(&goat2_contracts::ThreadId::from("thr_corrupt"))
            .is_none()
    );

    let core = FakeCore::start(vec![
        record(
            "t1",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_corrupt"}),
            "live",
        ),
        record(
            "t2",
            json!({LABEL_DATA: data_label, LABEL_THREAD: "thr_other_missing"}),
            "live",
        ),
    ])
    .await;

    // Seed terminal-sessions.json so Host::start definitely triggers the startup orphan sweep.
    let cfg = TerminalConfig {
        data_dir: data.clone(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    };
    std::fs::write(
        data.join("terminal-sessions.json"),
        serde_json::to_vec(&json!([
            {"address": "t1", "threadId": "thr_corrupt", "cwd": "/tmp"},
            {"address": "t2", "threadId": "thr_other_missing", "cwd": "/tmp"}
        ]))
        .unwrap(),
    )
    .unwrap();

    let mut lists = core.lists();
    let mut opts = HostOptions::new(data.clone(), 1, "token".into(), "/tmp".into());
    opts.terminal_config = Some(cfg);
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    // Wait until the startup sweep actually ran `terminal.list` on FakeCore.
    tokio::time::timeout(Duration::from_secs(10), lists.wait_for(|&n| n >= 1))
        .await
        .expect("startup sweep should run terminal.list")
        .unwrap();
    // Give the sweep task a moment to complete any follow-up RPCs (there should be none).
    tokio::time::sleep(Duration::from_millis(50)).await;

    let log = core.log();
    assert!(
        !log.iter()
            .any(|l| l.starts_with("kill ") || l.starts_with("rm ")),
        "startup sweep must never reap terminals while index_complete() is false; log={log:?}"
    );
    assert_eq!(
        host.terminals()
            .unwrap()
            .list("thr_corrupt")
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        host.terminals()
            .unwrap()
            .list("thr_other_missing")
            .await
            .unwrap()
            .len(),
        1
    );
    host.shutdown().await;

    // Case 2: Even when `index_complete()` is true, a thread whose folder still exists on disk
    // (e.g., mid-creation or unindexed dir without a card) is preserved while a genuinely deleted
    // thread (folder absent) IS reaped.
    let dir2 = tempfile::tempdir().unwrap();
    let data2 = dir2.path().to_path_buf();
    let data2_label = data2.display().to_string();
    let (store2, _) = LaneAStore::open(&data2).unwrap();
    assert!(store2.index_complete());
    // Create an unindexed folder on disk after opening the store (folder exists, no card).
    std::fs::create_dir_all(data2.join("threads").join("thr_folder_only")).unwrap();

    let core2 = FakeCore::start(vec![
        record(
            "t1",
            json!({LABEL_DATA: data2_label, LABEL_THREAD: "thr_folder_only"}),
            "live",
        ),
        record(
            "t2",
            json!({LABEL_DATA: data2_label, LABEL_THREAD: "thr_truly_deleted"}),
            "live",
        ),
    ])
    .await;
    std::fs::write(
        data2.join("terminal-sessions.json"),
        serde_json::to_vec(&json!([
            {"address": "t1", "threadId": "thr_folder_only", "cwd": "/tmp"},
            {"address": "t2", "threadId": "thr_truly_deleted", "cwd": "/tmp"}
        ]))
        .unwrap(),
    )
    .unwrap();

    let mut opts2 = HostOptions::new(data2.clone(), 1, "token".into(), "/tmp".into());
    opts2.terminal_config = Some(TerminalConfig {
        data_dir: data2.clone(),
        socket: core2.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 1 << 20,
    });
    let host2 = Host::open(
        opts2,
        Arc::new(store2),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data2).unwrap(),
    )
    .unwrap();
    host2.start(&[]).await.unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !core2.log().contains(&"rm t2".to_string()) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "expected truly deleted thread terminal t2 to be reaped; log={:?}",
            core2.log()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let log2 = core2.log();
    assert!(log2.contains(&"kill t2".to_string()), "{log2:?}");
    assert!(!log2.contains(&"kill t1".to_string()), "{log2:?}");
    assert!(!log2.contains(&"rm t1".to_string()), "{log2:?}");
    assert_eq!(
        host2
            .terminals()
            .unwrap()
            .list("thr_folder_only")
            .await
            .unwrap()
            .len(),
        1
    );

    host2.shutdown().await;
}

#[test]
fn terminal_workspace_env_injects_goat_scratch_for_worktree_and_local_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let data_dir = dir.path().join("data");
    let root = dir.path().join("project");
    let wt = dir.path().join("worktrees/project/feat-x");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&wt).unwrap();

    // Worktree workspace gets GOAT_SCRATCH matching resolve_worktree_scratch_dir(home, default_dir, wt).
    let wt_ws = goat2_contracts::ThreadWorkspace {
        mode: goat2_contracts::ThreadEnvMode::Worktree,
        root: root.display().to_string(),
        worktree_path: Some(wt.display().to_string()),
        branch: Some("feat-x".into()),
        base_ref: Some("main".into()),
        managed: true,
        preparation: None,
        note: None,
        repository: None,
        same_repository: None,
    };
    let wt_env = super::ws::workspace_env_with_options(Some(wt_ws), Some(&home), &data_dir);
    let expected_wt_scratch = crate::worktree::directory::resolve_worktree_scratch_dir(
        Some(&home),
        &data_dir.join("worktrees"),
        &wt,
    )
    .unwrap();
    assert_eq!(
        wt_env.get("GOAT_SCRATCH").map(String::as_str),
        Some(expected_wt_scratch.to_string_lossy().as_ref())
    );
    assert!(expected_wt_scratch.is_dir());

    // Local workspace (no worktree_path) gets GOAT_SCRATCH derived from root.
    let local_ws = goat2_contracts::ThreadWorkspace {
        mode: goat2_contracts::ThreadEnvMode::Local,
        root: root.display().to_string(),
        worktree_path: None,
        branch: None,
        base_ref: None,
        managed: false,
        preparation: None,
        note: None,
        repository: None,
        same_repository: None,
    };
    let local_env = super::ws::workspace_env_with_options(Some(local_ws), Some(&home), &data_dir);
    let expected_local_scratch = crate::worktree::directory::resolve_worktree_scratch_dir(
        Some(&home),
        &data_dir.join("worktrees"),
        &root,
    )
    .unwrap();
    assert_eq!(
        local_env.get("GOAT_SCRATCH").map(String::as_str),
        Some(expected_local_scratch.to_string_lossy().as_ref())
    );
    assert!(expected_local_scratch.is_dir());

    // Thread without a workspace gets empty env.
    assert!(super::ws::workspace_env_with_options(None, Some(&home), &data_dir).is_empty());
}
