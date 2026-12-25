//! GOAT 1 #3703 (P0-02.6): a checkpoint file restore ("Revert files too") keeps turn starts out of
//! the folder it rewrites, every folder inside it and every folder around it, and does not start while
//! a run uses the folder or one inside it. A run already going in a folder around it (a project root,
//! the home folder) does not stop it. As v1's `withCheckpointRestoreReservation` / `reserveTurnStart`
//! (`apps/server/src/workspace/checkpointRestoreReservation.ts:8-90` @ `905c3e48af9`), whose restore
//! reserves turn starts only.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{FollowUpMode, RunId, ThreadCard, ThreadCreated, ThreadId, ThreadKind};

use crate::api::WsHost;
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

fn git(cwd: &Path, args: &[&str]) {
    let status = goat2_host_testkit::git()
        .args([
            "-c",
            "user.name=GOAT Test",
            "-c",
            "user.email=test@goat.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(cwd)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

struct Fixture {
    _dir: tempfile::TempDir,
    repo: std::path::PathBuf,
    fake: FakeEngine,
    host: Host,
}

/// One repository in a plain folder, with a turn 1 checkpoint for 'thr-restorer' (a.txt v1, now v2
/// on disk), and one thread per extra folder inside the repository ("" is the plain folder holding it).
async fn fixture(script: FakeScript, others: &[(&str, &str)]) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("work");
    let repo = parent.join("repo");
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "v0\n").unwrap();
    std::fs::write(repo.join("sub").join("b.txt"), "b\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);

    let fake = FakeEngine::new(script);
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let (store, _) = LaneAStore::open(&data).unwrap();
    let store = Arc::new(store);
    let created = |title: &str, cwd: &Path| {
        let mut card: ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        card.engine.cwd = cwd.to_string_lossy().into_owned();
        ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: title.into(),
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
        }
    };
    store
        .create(&ThreadId::new("thr-restorer"), created("restorer", &repo))
        .unwrap();
    for (id, rel) in others {
        let cwd = if rel.is_empty() {
            parent.clone()
        } else {
            repo.join(rel)
        };
        store
            .create(&ThreadId::new(*id), created(id, &cwd))
            .unwrap();
    }
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        ..HostOptions::new(data.clone(), 1, "token".into(), "/tmp".into())
            .with_worktree_runtime(std::sync::Arc::new(crate::WorktreeRuntimeDispatch))
    };
    let stall = StallRecorder::open(&data).unwrap();
    let host = Host::open(opts, store.clone(), Arc::new(fake.clone()), stall).unwrap();
    host.start(&[]).await.unwrap();

    let restorer = ThreadId::new("thr-restorer");
    let cwd = repo.to_string_lossy().into_owned();
    let run = RunId::new("run-ckpt-1");
    host.forge_state()
        .checkpoints()
        .before_run_with(&restorer, &cwd, &run, crate::checkpoint::PreviousRun::None)
        .await;
    std::fs::write(repo.join("a.txt"), "v1\n").unwrap();
    host.forge_state()
        .checkpoints()
        .after_run(&restorer, &cwd, &run);
    for _ in 0..250 {
        if host
            .forge_state()
            .checkpoints()
            .has_checkpoint(&restorer, &cwd, 1)
            .await
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        host.forge_state()
            .checkpoints()
            .has_checkpoint(&restorer, &cwd, 1)
            .await
    );
    std::fs::write(repo.join("a.txt"), "v2\n").unwrap();
    Fixture {
        _dir: dir,
        repo,
        fake,
        host,
    }
}

fn revert_frame() -> goat2_contracts::ClientFrame {
    serde_json::from_value(serde_json::json!({
        "type": "revert_checkpoint",
        "reqId": "r-rev",
        "clientRequestId": "rev-overlap",
        "threadId": "thr-restorer",
        "turn": 1,
        "restoreFiles": true
    }))
    .unwrap()
}

async fn send(host: &Host, thread: &str) {
    let frame: goat2_contracts::ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "send_input",
        "reqId": format!("r-{thread}"),
        "clientRequestId": format!("send-{thread}"),
        "threadId": thread,
        "text": "hello",
        "mode": "followup"
    }))
    .unwrap();
    host.command(frame).await.expect("send_input accepted");
}

fn started(fake: &FakeEngine) -> Vec<String> {
    let mut ids: Vec<String> = fake
        .turn_attempts()
        .into_iter()
        .map(|(t, _)| t.as_str().to_owned())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

#[tokio::test]
async fn runs_starting_in_a_folder_inside_or_around_a_restore_wait_for_it() {
    let f = fixture(
        FakeScript::default(),
        &[("thr-inside", "sub"), ("thr-around", "")],
    )
    .await;
    let (entered, release) = f.host.forge_state().checkpoints().arm_restore_pause();
    let host = f.host.clone();
    let revert = tokio::spawn(async move { host.command(revert_frame()).await });
    entered
        .await
        .expect("restore paused inside its reservation");

    send(&f.host, "thr-inside").await;
    send(&f.host, "thr-around").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        started(&f.fake).is_empty(),
        "a turn started in an overlapping folder while files were being restored: {:?}",
        started(&f.fake)
    );

    release.send(()).unwrap();
    let value = revert.await.unwrap().expect("revert_checkpoint succeeded");
    assert!(value.checkpoint_revert.unwrap().restored_files);
    assert_eq!(
        std::fs::read_to_string(f.repo.join("a.txt")).unwrap(),
        "v1\n"
    );
    for _ in 0..250 {
        if started(&f.fake).len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(started(&f.fake), vec!["thr-around", "thr-inside"]);
}

#[tokio::test]
async fn a_restore_refuses_while_a_run_uses_a_folder_inside_it() {
    let (thread, rel) = ("thr-inside", "sub");
    let f = fixture(
        FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        },
        &[(thread, rel)],
    )
    .await;
    send(&f.host, thread).await;
    for _ in 0..250 {
        if !started(&f.fake).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(started(&f.fake), vec![thread.to_owned()]);

    let err = f
        .host
        .command(revert_frame())
        .await
        .expect_err("a restore must not rewrite files a running turn uses");
    assert_eq!(err.reason, "busy", "{thread}: {err:?}");
    assert_eq!(
        std::fs::read_to_string(f.repo.join("a.txt")).unwrap(),
        "v2\n",
        "{thread}: files were rewritten under a running turn"
    );
}

// A run already going in the plain folder around the repository does not stop the restore (v1 holds
// back turn starts only), so a thread running in the home folder never blocks "Revert files too".
#[tokio::test]
async fn a_run_already_going_around_the_folder_does_not_stop_a_restore() {
    let f = fixture(
        FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        },
        &[("thr-around", "")],
    )
    .await;
    send(&f.host, "thr-around").await;
    for _ in 0..250 {
        if !started(&f.fake).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(started(&f.fake), vec!["thr-around"]);
    let value = f
        .host
        .command(revert_frame())
        .await
        .expect("a restore is not stopped by a run around its folder");
    assert!(value.checkpoint_revert.unwrap().restored_files);
    assert_eq!(
        std::fs::read_to_string(f.repo.join("a.txt")).unwrap(),
        "v1\n"
    );
}

/// P0 2026-12-05 (review r1): a busy thread whose folder never answers, elsewhere on the host, must
/// not park the runtime worker of a restore (the idle check used to canonicalize every busy
/// thread's folder on it). The restore answers within the probe bound, failing closed (it cannot
/// tell whether that thread uses the same folder), and the runtime keeps serving.
#[test]
fn a_busy_thread_in_a_stuck_folder_never_parks_a_restore() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let stuck = elsewhere.path().join("stuck");
    std::fs::create_dir_all(&stuck).unwrap();
    let stuck_s = stuck.to_string_lossy().into_owned();
    let f = rt.block_on(fixture(
        FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        },
        // An absolute folder: the fixture joins it onto the repository, which keeps it as is.
        &[("thr-busy", stuck_s.as_str())],
    ));
    rt.block_on(send(&f.host, "thr-busy"));
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while started(&f.fake).is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "thr-busy never started"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let folder = goat2_host_worktree::fs_gate::test_hooks::stick(&stuck);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let host = f.host.clone();
    let asked = std::time::Instant::now();
    rt.spawn(async move {
        let _ = done_tx.send(host.command(revert_frame()).await);
    });
    // Wait (bounded) until the restore's probe of the stuck folder is parked, then arm the bound.
    assert!(
        folder.wait_entered(1, Duration::from_secs(10)),
        "the restore never probed the busy thread's folder"
    );
    let (ping_tx, ping_rx) = std::sync::mpsc::channel();
    rt.spawn(async move {
        let _ = ping_tx.send(());
    });
    assert!(
        ping_rx.recv_timeout(Duration::from_secs(3)).is_ok(),
        "the stuck folder parked the runtime worker"
    );
    let bound = goat2_host_worktree::fs_gate::PROBE_TIMEOUT * 2 + Duration::from_secs(10);
    let err = done_rx
        .recv_timeout(bound.saturating_sub(asked.elapsed()))
        .expect("the restore never answered")
        .expect_err("a restore cannot tell whether the stuck busy thread uses its folder");
    assert_eq!(err.reason, "busy", "{err:?}");
    assert!(err.message.contains("not responding"), "{err:?}");
    assert_eq!(
        std::fs::read_to_string(f.repo.join("a.txt")).unwrap(),
        "v2\n",
        "files were rewritten"
    );
    drop(folder);
    rt.block_on(f.host.shutdown());
    rt.shutdown_timeout(Duration::from_secs(5));
}
