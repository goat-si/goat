//! R1 (goat2_checkpoint_deleted_thread): `revert_checkpoint` with files against thread deletes
//! (hard and with a receipt) through the command API.

use super::*;
use crate::api::WsHost;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use goat2_contracts::{FollowUpMode, ThreadCard, ThreadCreated};

struct Fixture {
    _dir: tempfile::TempDir,
    repo: std::path::PathBuf,
    host: Host,
    thread: ThreadId,
}

fn git(repo: &std::path::Path, args: &[&str]) {
    assert!(
        goat2_host_testkit::git()
            .current_dir(repo)
            .args(args)
            .status()
            .unwrap()
            .success()
    );
}

/// A thread with a turn-1 checkpoint (a.txt = "v1") and a dirty folder (a.txt = "after").
async fn fixture(receipts: bool) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "test@example.com"]);
    git(&repo, &["config", "user.name", "Test"]);
    std::fs::write(repo.join("a.txt"), "v0\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);

    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.engine.cwd = repo.to_string_lossy().into_owned();
    let thread = ThreadId::new("thr-revert-delete");
    store
        .create(
            &thread,
            ThreadCreated {
                kind: ThreadKind::User,
                title: "t".into(),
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
            },
        )
        .unwrap();
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        soft_delete_receipts: Some(receipts),
        ..HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into())
    };
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(
        opts,
        store,
        Arc::new(FakeEngine::new(FakeScript::default())),
        stall,
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let cwd = repo.to_string_lossy().into_owned();
    let run = RunId::new("run-1");
    host.inner
        .checkpoints
        .before_run_with(&thread, &cwd, &run, crate::checkpoint::PreviousRun::None)
        .await;
    std::fs::write(repo.join("a.txt"), "v1\n").unwrap();
    host.inner.checkpoints.after_run(&thread, &cwd, &run);
    for _ in 0..200 {
        if host
            .inner
            .checkpoints
            .has_checkpoint(&thread, &cwd, 1)
            .await
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        host.inner
            .checkpoints
            .has_checkpoint(&thread, &cwd, 1)
            .await
    );
    std::fs::write(repo.join("a.txt"), "after\n").unwrap();
    Fixture {
        _dir: dir,
        repo,
        host,
        thread,
    }
}

fn revert(thread: &ThreadId) -> goat2_contracts::ClientFrame {
    serde_json::from_value(serde_json::json!({
        "type": "revert_checkpoint",
        "reqId": "r-revert",
        "clientRequestId": "revert-1",
        "threadId": thread,
        "turn": 1,
        "restoreFiles": true
    }))
    .unwrap()
}

/// R1 P1-1: a delete that comes while a file restore is under way waits for it; the restore
/// finishes on a live thread and the delete then removes it.
#[tokio::test]
async fn a_delete_waits_for_a_file_restore_under_way() {
    for receipts in [false, true] {
        let fx = fixture(receipts).await;
        let (entered, release) = fx.host.inner.checkpoints.arm_restore_pause();
        let revert_task = {
            let (host, frame) = (fx.host.clone(), revert(&fx.thread));
            tokio::spawn(async move { host.command(frame).await })
        };
        entered.await.unwrap();
        let mut delete_task = {
            let (host, thread) = (fx.host.clone(), fx.thread.clone());
            tokio::spawn(async move { host.delete_thread(&thread).await })
        };
        // A bounded wait for something that must not happen: the delete stays behind the restore.
        assert!(
            tokio::time::timeout(Duration::from_secs(2), &mut delete_task)
                .await
                .is_err(),
            "receipts={receipts}: the delete finished while the restore was under way"
        );
        assert!(fx.host.inner.store.card(&fx.thread).is_some());
        release.send(()).unwrap();
        let reverted = revert_task.await.unwrap();
        assert!(
            reverted.is_ok_and(|v| v.checkpoint_revert.unwrap().restored_files),
            "receipts={receipts}"
        );
        assert_eq!(
            std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
            "v1\n"
        );
        delete_task.await.unwrap().unwrap();
        assert!(fx.host.inner.store.card(&fx.thread).is_none());
    }
}

/// R1 P2: a delete that completes after the command's first checks but before the restore takes
/// its locks answers thread_not_found (never busy), and the folder is left as it was.
#[tokio::test]
async fn a_delete_before_the_restore_locks_answers_thread_not_found() {
    for receipts in [false, true] {
        let fx = fixture(receipts).await;
        let (entered, release) = fx.host.inner.checkpoints.arm_restore_pause_before_locks();
        let revert_task = {
            let (host, frame) = (fx.host.clone(), revert(&fx.thread));
            tokio::spawn(async move { host.command(frame).await })
        };
        entered.await.unwrap();
        fx.host.delete_thread(&fx.thread).await.unwrap();
        release.send(()).unwrap();
        let error = revert_task
            .await
            .unwrap()
            .expect_err("a revert for a deleted thread must be refused");
        assert_eq!(
            error.reason, "thread_not_found",
            "receipts={receipts}: {error:?}"
        );
        assert_eq!(
            std::fs::read_to_string(fx.repo.join("a.txt")).unwrap(),
            "after\n"
        );
    }
}
