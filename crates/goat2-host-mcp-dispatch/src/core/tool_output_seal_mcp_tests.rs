//! The tool output seal test of goat2-host-core that runs McpHost tools (thread.start, worktree.list) on a
//! whole Host after its worktree was removed.

use super::*;
use crate::HostMcp as _;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::ThreadStore as _;
use goat2_contracts::RunId;
use goat2_contracts::ThreadId;
use goat2_contracts::ThreadKind;
use std::sync::Arc;
use std::time::Duration;

#[tokio::test]
async fn removed_worktree_refuses_revert_file_write_terminal_child_launch_and_worktree_list() {
    use crate::api::{Caller, McpHost, WorktreeListArgs, WsHost, thread_start_input};
    use goat2_contracts::{FollowUpMode, ProjectId, ThreadCard, ThreadCreated};

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let worktree = dir.path().join("wt-removed");
    std::fs::create_dir(&repo).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "test@example.com"][..],
        &["config", "user.name", "Test"][..],
    ] {
        assert!(
            goat2_host_testkit::git()
                .current_dir(&repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    std::fs::write(repo.join("a.txt"), "main-tracked\n").unwrap();
    for args in [&["add", "."][..], &["commit", "-q", "-m", "init"][..]] {
        assert!(
            goat2_host_testkit::git()
                .current_dir(&repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    std::fs::write(repo.join("owner-untracked.txt"), "keep-me\n").unwrap();
    let main_tracked_before = std::fs::read(repo.join("a.txt")).unwrap();
    let main_untracked_before = std::fs::read(repo.join("owner-untracked.txt")).unwrap();

    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        ..HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into())
    };
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(
        opts,
        store.clone(),
        Arc::new(FakeEngine::new(FakeScript::default())),
        stall,
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    // Register a project pointing at the main checkout so worktree_list has a project_id.
    let project_res = host
        .command(
            serde_json::from_value(serde_json::json!({
                "type": "create_project",
                "reqId": "r-proj",
                "clientRequestId": "k-proj",
                "title": "Main Repo",
                "workspaceRoot": repo.to_string_lossy(),
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let project_id: ProjectId = project_res.project_created.unwrap().project.id;

    // Create a worktree thread whose worktree directory does not exist (removed/cleaned up).
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.engine.cwd = repo.to_string_lossy().into_owned();
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(serde_json::json!({
        "mode": "worktree",
        "root": repo.to_string_lossy(),
        "worktreePath": worktree.to_string_lossy(),
        "branch": "goat2/removed",
        "baseRef": "main",
        "managed": true,
        "preparation": null
    }))
    .unwrap();
    let tid = ThreadId::new("thr-removed-wt");
    store
        .create(
            &tid,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "removed-wt".into(),
                project_id: Some(project_id),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: Some(workspace),
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();

    // 1. Revert is refused with readable worktree-missing + conversation-rewind guidance.
    let rev_err = host
        .command(
            serde_json::from_value(serde_json::json!({
                "type": "revert_checkpoint",
                "reqId": "r-rev",
                "clientRequestId": "k-rev",
                "threadId": tid,
                "turn": 1,
                "restoreFiles": true
            }))
            .unwrap(),
        )
        .await
        .expect_err("revert on removed worktree must fail");
    let rev_text = format!("{rev_err:?}");
    assert!(rev_text.contains("no longer exists"), "{rev_text}");
    assert!(
        rev_text.contains("Rewinding the conversation still works"),
        "{rev_text}"
    );

    // 2. Host file write is refused for both the main checkout and the removed worktree.
    for (key, target) in [
        ("k-write-main", repo.to_string_lossy().into_owned()),
        ("k-write-wt", worktree.to_string_lossy().into_owned()),
    ] {
        let write_err = host
            .command(
                serde_json::from_value(serde_json::json!({
                    "type": "workspace_write_file",
                    "reqId": format!("r-{key}"),
                    "clientRequestId": key,
                    "cwd": target,
                    "threadId": tid,
                    "relativePath": "a.txt",
                    "contents": "overwritten\n"
                }))
                .unwrap(),
            )
            .await
            .expect_err("workspace_write_file must refuse when worktree is removed");
        assert_eq!(write_err.reason, "not_available");
    }

    // 3. Terminal start is refused.
    let term_err = crate::terminal::ws::open(
        &host,
        host.files_state().terminals(),
        "k-term",
        &tid,
        None,
        None,
        80,
        24,
    )
    .await
    .expect_err("terminal start must refuse when worktree is removed");
    assert!(
        term_err.message.contains("no longer exists"),
        "{term_err:?}"
    );

    // 4. Child launch inheriting parent cwd is refused with worktree_missing.
    let active_run = RunId::new("run-1");
    host.runtime_table().lock().unwrap().insert(
        tid.clone(),
        super::Runtime {
            active_run: Some(active_run.clone()),
            session_alive: true,
            process_generation: 1,
            ..super::Runtime::default()
        },
    );
    let caller = Caller {
        thread_id: tid.clone(),
        run_id: active_run,
        process_generation: 1,
        kind: ThreadKind::User,
    };
    let child_res = host
        .mcp()
        .thread_start(&caller, thread_start_input("do child task"))
        .await;
    assert_eq!(
        child_res.error().map(|e| e.reason.as_str()),
        Some("worktree_missing"),
        "{child_res:?}"
    );

    // 5. worktree_list (mcp_ops.rs:2447) returns worktree_missing instead of main checkout refs.
    let refs_res = host
        .mcp()
        .worktree_list(
            &caller,
            WorktreeListArgs {
                thread_id: Some(tid.clone()),
                query: None,
                cursor: None,
                limit: None,
                ref_kind: None,
                include_matching_remote_refs: None,
            },
        )
        .await;
    assert_eq!(
        refs_res.error().map(|e| e.reason.as_str()),
        Some("worktree_missing"),
        "{refs_res:?}"
    );

    // 6. vcs_diff (D31 item 1) returns Unavailable with the readable missing-worktree message
    //    and never leaks main-checkout sentinel files.
    let diff = crate::checkpoint::serve_diff(
        host.store().as_ref(),
        host.forge_state().checkpoints(),
        &tid,
        &goat2_contracts::DiffScope::Uncommitted,
        None,
        false,
        None,
    )
    .await
    .expect("serve_diff returns a DiffList for an existing thread");
    assert_eq!(diff.state, goat2_contracts::DiffListState::Unavailable);
    assert!(
        diff.message
            .as_deref()
            .is_some_and(|m| m.contains("no longer exists")),
        "{diff:?}"
    );
    assert!(
        diff.files.is_empty(),
        "missing worktree must never leak main checkout files: {:?}",
        diff.files
    );

    // 7. Main checkout tracked AND untracked files are byte-identical.
    assert_eq!(
        std::fs::read(repo.join("a.txt")).unwrap(),
        main_tracked_before
    );
    assert_eq!(
        std::fs::read(repo.join("owner-untracked.txt")).unwrap(),
        main_untracked_before
    );
}
