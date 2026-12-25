//! End-to-end host tests for `ClientFrame::RevertCheckpoint` and undo safety.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    AgentSurfaceErrorCode, ClientFrame, FollowUpMode, RunId, ThreadCard, ThreadCreated, ThreadId,
    ThreadKind,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};

fn git(repo: &Path, args: &[&str]) {
    let status = goat2_host_testkit::git()
        .current_dir(repo)
        .args(args)
        .status()
        .expect("git");
    assert!(status.success(), "git {args:?} failed");
}

struct Harness {
    _dir: tempfile::TempDir,
    repo: std::path::PathBuf,
    store: Arc<LaneAStore>,
    host: Host,
    fake: FakeEngine,
    thread: ThreadId,
}

async fn setup_harness(with_git: bool, auto_finish: bool) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    if with_git {
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "test@example.com"]);
        git(&repo, &["config", "user.name", "Test"]);
        std::fs::write(repo.join("a.txt"), "initial-a\n").unwrap();
        std::fs::write(repo.join("b.txt"), "initial-b\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "initial"]);
    } else {
        std::fs::write(repo.join("plain.txt"), "not a repo\n").unwrap();
    }

    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish,
        ..FakeScript::default()
    });
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.engine.cwd = repo.to_string_lossy().into_owned();

    let thread = ThreadId::new("thr-revert");
    store
        .create(
            &thread,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "revert test".into(),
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
                engine: card.engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();

    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        ..HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into())
    };
    let stall = StallRecorder::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let host = Host::open(opts, store.clone(), Arc::new(fake.clone()), stall).unwrap();
    host.start(&[]).await.unwrap();
    Harness {
        _dir: dir,
        repo,
        store,
        host,
        fake,
        thread,
    }
}

fn revert_frame(
    key: &str,
    thread_id: &ThreadId,
    turn: Option<u32>,
    restore_files: bool,
    undo: Option<bool>,
) -> ClientFrame {
    ClientFrame::RevertCheckpoint {
        machine: None,
        req_id: format!("req-{key}"),
        client_request_id: key.to_owned(),
        thread_id: thread_id.clone(),
        turn,
        restore_files,
        undo,
    }
}

async fn record_checkpoint_turn(h: &Harness, run_id: &str, edit: impl FnOnce(&Path)) {
    let svc = h.host.checkpoints().expect("checkpoints service");
    let cwd = h.repo.to_string_lossy().into_owned();
    let run = RunId::new(run_id);
    let prev = h
        .host
        .store()
        .latest_run_started(&h.thread)
        .ok()
        .flatten()
        .map_or(
            goat2_host::checkpoint::PreviousRun::None,
            goat2_host::checkpoint::PreviousRun::Run,
        );
    svc.before_run_with(&h.thread, &cwd, &run, prev).await;
    edit(&h.repo);
    svc.after_run(&h.thread, &cwd, &run);
    // Wait until the checkpoint is visible via `has_checkpoint` / `diff_list`.
    for _ in 0..100 {
        let list = svc
            .diff_list(
                &h.thread,
                &cwd,
                &goat2_contracts::DiffScope::Turn,
                Some(&run),
                false,
                None,
            )
            .await;
        if list.state == goat2_contracts::DiffListState::Ready {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn revert_checkpoint_restores_turn_1_and_turn_0_and_supports_undo() {
    let h = setup_harness(true, true).await;

    // Turn 1: modify a.txt, delete b.txt, create c.txt.
    record_checkpoint_turn(&h, "run-1", |repo| {
        std::fs::write(repo.join("a.txt"), "turn1-a\n").unwrap();
        std::fs::remove_file(repo.join("b.txt")).unwrap();
        std::fs::write(repo.join("c.txt"), "turn1-c\n").unwrap();
    })
    .await;

    // Post-turn-1 mutations: modify a.txt, add untracked d.txt.
    std::fs::write(h.repo.join("a.txt"), "dirty-a\n").unwrap();
    std::fs::write(h.repo.join("d.txt"), "dirty-untracked\n").unwrap();

    // 1. Revert to turn 1 with restore_files: true.
    let res = h
        .host
        .command(revert_frame("rev-1", &h.thread, Some(1), true, None))
        .await
        .expect("revert to turn 1")
        .checkpoint_revert
        .expect("checkpointRevert payload");
    assert_eq!(res.thread_id, h.thread);
    assert_eq!(res.reverted_to_turn, Some(1));
    assert!(res.restored_files);
    assert!(res.restored_commit.is_some());
    assert!(res.undo_available);
    assert_eq!(
        std::fs::read_to_string(h.repo.join("a.txt")).unwrap(),
        "turn1-a\n"
    );
    assert!(!h.repo.join("b.txt").exists());
    assert_eq!(
        std::fs::read_to_string(h.repo.join("c.txt")).unwrap(),
        "turn1-c\n"
    );
    assert!(!h.repo.join("d.txt").exists());

    // 2. Undo restores the exact pre-revert dirty state (including d.txt!).
    let undo_res = h
        .host
        .command(revert_frame("undo-1", &h.thread, None, true, Some(true)))
        .await
        .expect("undo revert")
        .checkpoint_revert
        .expect("checkpointRevert payload");
    assert_eq!(undo_res.reverted_to_turn, None);
    assert!(undo_res.restored_files);
    assert!(undo_res.restored_commit.is_some());
    assert!(undo_res.undo_available);
    assert_eq!(
        std::fs::read_to_string(h.repo.join("a.txt")).unwrap(),
        "dirty-a\n"
    );
    assert_eq!(
        std::fs::read_to_string(h.repo.join("d.txt")).unwrap(),
        "dirty-untracked\n"
    );

    // 3. Revert to turn 0 restores original tracked files (including deleted b.txt) and removes c.txt/d.txt.
    let res0 = h
        .host
        .command(revert_frame("rev-0", &h.thread, Some(0), true, None))
        .await
        .expect("revert to turn 0")
        .checkpoint_revert
        .expect("checkpointRevert payload");
    assert_eq!(res0.reverted_to_turn, Some(0));
    assert!(res0.restored_files);
    assert!(res0.undo_available);
    assert_eq!(
        std::fs::read_to_string(h.repo.join("a.txt")).unwrap(),
        "initial-a\n"
    );
    assert_eq!(
        std::fs::read_to_string(h.repo.join("b.txt")).unwrap(),
        "initial-b\n"
    );
    assert!(!h.repo.join("c.txt").exists());
    assert!(!h.repo.join("d.txt").exists());
}

#[tokio::test]
async fn revert_checkpoint_restore_files_false_does_not_mutate_disk() {
    let h = setup_harness(true, true).await;
    record_checkpoint_turn(&h, "run-1", |repo| {
        std::fs::write(repo.join("a.txt"), "turn1-a\n").unwrap();
    })
    .await;
    std::fs::write(h.repo.join("a.txt"), "keep-me\n").unwrap();

    let res = h
        .host
        .command(revert_frame("no-files", &h.thread, Some(0), false, None))
        .await
        .expect("restore_files=false succeeds")
        .checkpoint_revert
        .expect("payload");
    assert_eq!(res.reverted_to_turn, Some(0));
    assert!(!res.restored_files);
    assert_eq!(res.restored_commit, None);
    assert!(!res.undo_available);
    assert_eq!(
        std::fs::read_to_string(h.repo.join("a.txt")).unwrap(),
        "keep-me\n"
    );
}

#[tokio::test]
async fn revert_checkpoint_refuses_invalid_args_missing_thread_unknown_turn_and_non_git() {
    let h = setup_harness(true, true).await;

    // Both undo=true and turn=Some(1) -> invalid_request.
    let err = h
        .host
        .command(revert_frame(
            "bad-both",
            &h.thread,
            Some(1),
            true,
            Some(true),
        ))
        .await
        .unwrap_err();
    assert_eq!(err.code, AgentSurfaceErrorCode::InvalidRequest);
    assert_eq!(err.reason, "invalid_request");

    // Neither undo=true nor turn -> invalid_request.
    let err = h
        .host
        .command(revert_frame("bad-neither", &h.thread, None, true, None))
        .await
        .unwrap_err();
    assert_eq!(err.code, AgentSurfaceErrorCode::InvalidRequest);

    // Unknown thread -> thread_not_found.
    let err = h
        .host
        .command(revert_frame(
            "missing-thread",
            &ThreadId::new("does-not-exist"),
            Some(0),
            true,
            None,
        ))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "thread_not_found");

    // Unknown turn -> not_available.
    let err = h
        .host
        .command(revert_frame(
            "missing-turn",
            &h.thread,
            Some(99),
            true,
            None,
        ))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "not_available");

    // Undo before any revert -> not_available.
    let err = h
        .host
        .command(revert_frame(
            "missing-undo",
            &h.thread,
            None,
            true,
            Some(true),
        ))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "not_available");

    // Non-git repo -> not_available when restore_files=true.
    let non_git = setup_harness(false, true).await;
    let err = non_git
        .host
        .command(revert_frame(
            "non-git",
            &non_git.thread,
            Some(0),
            true,
            None,
        ))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "not_available");
}

#[tokio::test]
async fn revert_checkpoint_refuses_while_turn_is_active() {
    let h = setup_harness(true, false).await;
    record_checkpoint_turn(&h, "run-0", |repo| {
        std::fs::write(repo.join("a.txt"), "saved\n").unwrap();
    })
    .await;

    // Start an active turn (auto_finish=false keeps it running).
    let send: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "send_input",
        "reqId": "r-send",
        "clientRequestId": "send-1",
        "threadId": h.thread,
        "text": "keep running",
        "mode": "followup"
    }))
    .unwrap();
    h.host.command(send).await.expect("send_input");
    for _ in 0..100 {
        if !h.fake.turn_attempts().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!h.fake.turn_attempts().is_empty());

    let err = h
        .host
        .command(revert_frame("busy-revert", &h.thread, Some(1), true, None))
        .await
        .unwrap_err();
    assert_eq!(err.code, AgentSurfaceErrorCode::Conflict);
    assert_eq!(err.reason, "busy");
    assert!(
        err.message.contains("Interrupt the current turn"),
        "{}",
        err.message
    );
}

#[tokio::test]
async fn revert_undo_is_invalidated_when_a_new_turn_starts() {
    let h = setup_harness(true, true).await;
    record_checkpoint_turn(&h, "run-1", |repo| {
        std::fs::write(repo.join("a.txt"), "turn-1\n").unwrap();
    })
    .await;
    record_checkpoint_turn(&h, "run-2", |repo| {
        std::fs::write(repo.join("a.txt"), "turn-2\n").unwrap();
    })
    .await;

    // Roll back to turn 1 (captures undo safety snapshot of turn-2).
    let res = h
        .host
        .command(revert_frame("rev-t1", &h.thread, Some(1), true, None))
        .await
        .expect("revert to turn 1");
    assert!(res.checkpoint_revert.as_ref().unwrap().undo_available);
    assert_eq!(
        std::fs::read_to_string(h.repo.join("a.txt")).unwrap(),
        "turn-1\n"
    );

    // A new turn starts and edits a.txt -> before_run must invalidate the pre-rollback undo ref.
    record_checkpoint_turn(&h, "run-3", |repo| {
        std::fs::write(repo.join("a.txt"), "turn-3-new-work\n").unwrap();
    })
    .await;

    // Attempting stale undo after the newer turn must be refused and must NOT overwrite turn-3.
    let err = h
        .host
        .command(revert_frame(
            "stale-undo",
            &h.thread,
            None,
            true,
            Some(true),
        ))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "not_available");
    assert_eq!(
        std::fs::read_to_string(h.repo.join("a.txt")).unwrap(),
        "turn-3-new-work\n"
    );
}

#[tokio::test]
async fn revert_checkpoint_refuses_when_another_busy_thread_shares_folder() {
    let h = setup_harness(true, false).await;
    record_checkpoint_turn(&h, "run-0", |repo| {
        std::fs::write(repo.join("a.txt"), "saved\n").unwrap();
    })
    .await;

    // Create a second thread sharing the exact same repo cwd and start an active turn on it.
    let other_id = ThreadId::new("thr-other-busy");
    let source_card = h.store.card(&h.thread).expect("source card");
    h.store
        .create(
            &other_id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "Other active thread".into(),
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
                engine: source_card.engine,
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .expect("create other thread");
    let send_other: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "send_input",
        "reqId": "r-send-other",
        "clientRequestId": "send-other",
        "threadId": other_id,
        "text": "editing shared folder",
        "mode": "followup"
    }))
    .unwrap();
    h.host.command(send_other).await.expect("send_input other");
    for _ in 0..100 {
        if !h.fake.turn_attempts().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!h.fake.turn_attempts().is_empty());

    let err = h
        .host
        .command(revert_frame("shared-busy", &h.thread, Some(0), true, None))
        .await
        .unwrap_err();
    assert_eq!(err.code, AgentSurfaceErrorCode::Conflict);
    assert_eq!(err.reason, "busy");
    assert!(
        err.message.contains("Another active thread"),
        "{}",
        err.message
    );
}
