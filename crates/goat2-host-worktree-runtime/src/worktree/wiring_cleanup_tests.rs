//! Orphan fork cleanup startup/shutdown tests (moved from `goat2-host-core/src/core/shutdown_tests.rs`, P16-1 C2.2).

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::ThreadId;
use goat2_host_core::core::{Host, HostOptions};
use goat2_host_core::stall::StallRecorder;
use goat2_host_core::store::ThreadStore;

/// Safety bound for waits on a paused cleanup. The cleanup in these tests stays paused until
/// the test releases it, so an operation that waited on it would never finish: a long bound
/// still proves it does not wait, without failing on a loaded machine's scheduling delay.
const PAUSED_BOUND: Duration = Duration::from_secs(60);

#[tokio::test]
async fn stalled_orphan_cleanup_does_not_block_send_input() {
    use crate::api::WsHost;
    use crate::worktree::wiring::{
        ForkAdmission, StoredLaunch,
        test_hooks::{CLAIM_PAUSES, CLAIM_WAIT_READY, GIT_DEADLINES, Pause},
    };
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "Test"],
        &["config", "user.email", "test@example.invalid"],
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
    std::fs::write(repo.join("tracked"), "base\n").unwrap();
    for args in [&["add", "."][..], &["commit", "-q", "-m", "base"]] {
        assert!(
            goat2_host_testkit::git()
                .current_dir(&repo)
                .args(args)
                .status()
                .unwrap()
                .success()
        );
    }
    let snapshot = crate::worktree::carry::capture::capture_snapshot(
        &crate::worktree::git::Git::default(),
        &repo,
    )
    .await
    .unwrap();
    let oid = snapshot.commit_oid.clone();
    let reference = snapshot.into_published();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let mut card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.engine.cwd = repo.to_string_lossy().into_owned();
    let created = goat2_contracts::ThreadCreated {
        capability_ceiling: None,
        kind: goat2_contracts::ThreadKind::User,
        title: "source".into(),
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
        follow_up_mode: goat2_contracts::FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    };
    let source = ThreadId::new("cleanup-source");
    store.create(&source, created.clone()).unwrap();
    let send_source = ThreadId::new("cleanup-independent-send");
    store.create(&send_source, created.clone()).unwrap();
    let key = "cleanup-stalled-key";
    let digest: String = Sha256::digest(key.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let orphan = ThreadId::new(format!("thr_fork_{}", &digest[..24]));
    let mut orphan_created = created;
    orphan_created.client_request_id = Some(key.into());
    let strategy = serde_json::from_value(serde_json::json!({"type":"worktree", "baseRef":"main", "branch":"stalled", "startFromOrigin":false})).unwrap();
    crate::worktree::wiring::save_launch(
        dir.path(),
        &orphan,
        &StoredLaunch {
            strategy,
            extras: crate::worktree::prepare::PrepareExtras {
                skip_setup: false,
                carry_snapshot: Some(reference.clone()),
                carry_snapshot_oid: Some(oid.clone()),
            },
            planned_branch: None,
            created: None,
            fork_admission: Some(ForkAdmission {
                created: orphan_created,
                source_root: repo.clone(),
                snapshot_oid: Some(oid),
            }),
        },
    )
    .unwrap();
    let launch_path = dir
        .path()
        .join("worktree-launch")
        .join(format!("{}.json", orphan.as_str()));
    std::fs::OpenOptions::new()
        .write(true)
        .open(&launch_path)
        .unwrap()
        .set_times(
            std::fs::FileTimes::new()
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(25 * 60 * 60)),
        )
        .unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
            .with_worktree_runtime(Arc::new(crate::WorktreeRuntimeDispatch)),
        store,
        Arc::new(goat2_host_core::engine::fake::FakeEngine::new(
            Default::default(),
        )),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let pause = Arc::new(Pause {
        ready: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    CLAIM_PAUSES
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf(), pause.clone());
    GIT_DEADLINES
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf(), Duration::from_secs(120));
    host.start(&[]).await.unwrap();
    tokio::time::timeout(PAUSED_BOUND, pause.ready.notified())
        .await
        .expect("cleanup reached stalled git boundary");
    let frame = serde_json::from_value(serde_json::json!({"type":"send_input", "reqId":"r", "clientRequestId":"independent-send", "threadId":send_source, "text":"hello", "mode":"followup"})).unwrap();
    let result = tokio::time::timeout(PAUSED_BOUND, host.command(frame)).await;
    assert!(result.is_ok(), "send_input waited on stalled cleanup");
    assert!(result.unwrap().is_ok());
    tokio::time::timeout(PAUSED_BOUND, async {
            loop {
                let lines = host.store().read_after(&send_source, 0).unwrap();
                if lines.iter().any(|line| matches!(&line.event, goat2_contracts::LogEvent::RunFinished(f) if f.outcome == goat2_contracts::RunOutcome::Completed)) {
                    break;
                }
                // discipline-allow: test-fixed-sleep moved unchanged from core/mod.rs
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("independent send finished while cleanup was stalled");
    let waiting_ready = Arc::new(tokio::sync::Notify::new());
    CLAIM_WAIT_READY
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf(), waiting_ready.clone());
    let request = serde_json::from_value(serde_json::json!({"type":"fork_thread", "reqId":"fork", "clientRequestId":key, "threadId":source, "worktree":{}})).unwrap();
    let fork = {
        let host = host.clone();
        tokio::spawn(async move { host.command(request).await })
    };
    tokio::time::timeout(PAUSED_BOUND, waiting_ready.notified())
        .await
        .expect("same-key fork waits for cleanup");
    assert!(!fork.is_finished());
    pause.release.notify_one();
    tokio::time::timeout(PAUSED_BOUND, async {
        loop {
            if !launch_path.exists() {
                let status = tokio::process::Command::from(goat2_host_testkit::git())
                    .current_dir(&repo)
                    .args(["rev-parse", "--verify", "--end-of-options", &reference])
                    .output()
                    .await
                    .expect("inspect snapshot ref");
                if !status.status.success() {
                    break;
                }
            }
            // discipline-allow: test-fixed-sleep moved unchanged from core/mod.rs
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("orphan launch and snapshot ref removed");
    let reply = tokio::time::timeout(PAUSED_BOUND, fork)
        .await
        .expect("same-key fork is released")
        .unwrap();
    let error = reply.unwrap_err();
    assert_eq!(error.reason, "not_available");
    assert_eq!(error.message, "no eligible finished source run");
    assert!(host.fork_cleanup_claims().lock().unwrap().is_empty());
    host.shutdown().await;
    GIT_DEADLINES.lock().unwrap().remove(dir.path());
}

#[tokio::test]
async fn startup_does_not_wait_for_stalled_fork_cleanup() {
    use crate::worktree::wiring::test_hooks::{PAUSES, Pause};
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
            .with_worktree_runtime(Arc::new(crate::WorktreeRuntimeDispatch)),
        Arc::new(store),
        Arc::new(goat2_host_core::engine::fake::FakeEngine::new(
            Default::default(),
        )),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let pause = Arc::new(Pause {
        ready: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    PAUSES
        .lock()
        .unwrap()
        .insert(dir.path().to_path_buf(), pause.clone());
    let starting = {
        let host = host.clone();
        tokio::spawn(async move { host.start(&[]).await })
    };
    tokio::time::timeout(PAUSED_BOUND, pause.ready.notified())
        .await
        .expect("cleanup entered");
    tokio::time::timeout(PAUSED_BOUND, starting)
        .await
        .expect("startup does not wait for cleanup")
        .unwrap()
        .unwrap();
    host.shutdown().await;
}
