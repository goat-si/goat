use super::*;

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
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        store,
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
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
                let lines = host.inner.store.read_after(&send_source, 0).unwrap();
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
    assert!(host.inner.fork_cleanup_claims.lock().unwrap().is_empty());
    host.shutdown().await;
    GIT_DEADLINES.lock().unwrap().remove(dir.path());
}

#[tokio::test]
async fn startup_does_not_wait_for_stalled_fork_cleanup() {
    use crate::worktree::wiring::test_hooks::{PAUSES, Pause};
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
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

/// P5-T delete review r3 (P1): retiring a deleted thread's actor removes its map entry and
/// tells it to end in one step, and never removes a newer actor that took the id.
#[tokio::test]
async fn retiring_a_deleted_actor_never_removes_a_newer_one() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let id = ThreadId::new("thr_retire".to_owned());
    let (old, mut old_rx) = mpsc::unbounded_channel();
    let (newer, _newer_rx) = mpsc::unbounded_channel();
    // A newer actor already holds the id: a late retire of the old one leaves it in place.
    host.inner
        .actors
        .lock()
        .unwrap()
        .insert(id.clone(), newer.clone());
    host.retire_actor(&id, &old);
    assert!(matches!(old_rx.try_recv(), Ok(Msg::Forget)));
    assert!(
        host.inner
            .actors
            .lock()
            .unwrap()
            .get(&id)
            .is_some_and(|tx| tx.same_channel(&newer))
    );
    // The deleted actor still holds the id: its entry is gone by the time it is told to end.
    host.inner
        .actors
        .lock()
        .unwrap()
        .insert(id.clone(), old.clone());
    host.retire_actor(&id, &old);
    assert!(matches!(old_rx.try_recv(), Ok(Msg::Forget)));
    assert!(host.inner.actors.lock().unwrap().get(&id).is_none());
}

/// Holds a Host clone and drops it slowly, as an aborted actor or flusher still being torn
/// down does.
struct SlowDrop(#[allow(dead_code)] Host);
impl Drop for SlowDrop {
    fn drop(&mut self) {
        // discipline-allow: test-fixed-sleep moved unchanged from core/mod.rs
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// P3-T: shutdown returned while an aborted task still held a Host clone (and the store
/// lock), so reopening the data folder right after could find it locked. Fails on the old
/// shutdown (count 2), passes once shutdown waits for its aborted tasks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_returns_after_its_aborted_tasks_dropped_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        stall,
    )
    .unwrap();
    let guard = SlowDrop(host.clone());
    let task = tokio::spawn(async move {
        let _guard = guard;
        std::future::pending::<()>().await;
    });
    host.track(&task);
    host.shutdown().await;
    assert_eq!(
        Arc::strong_count(&host.inner),
        1,
        "an aborted task still holds the host"
    );
}

/// goat2_win_store_write_gate (Desk B bounce): the checkpoint service's thread write gate held
/// the thread store, and the service outlives the host (an end-of-run seal task spawned by
/// `after_run` holds it), so the store lock outlived the host and reopening the data folder
/// right after a restart found it locked. Fails while the gate holds the store strongly.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_store_lock_is_released_while_a_service_with_a_write_gate_outlives_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        stall,
    )
    .unwrap();
    // Stand-ins for a seal task and a terminal reader still running after the host is gone.
    let checkpoints = host.inner.forge.checkpoints().clone();
    let terminals = host.inner.files.terminals().clone();
    host.shutdown().await;
    assert_eq!(Arc::strong_count(&host.inner), 1);
    drop(host);
    let reopened = crate::store::LaneAStore::open(dir.path());
    assert!(
        reopened.is_ok(),
        "the data folder is still locked after the host dropped: {:?}",
        reopened.err()
    );
    drop((checkpoints, terminals));
}

/// goat2_win_store_write_gate review R1 P1: an end-of-run seal still running when its host
/// shuts down must never capture, publish or delete a ref, or write an index, after the next
/// host owns the folder. The seal is held after taking its locks (before any side effect);
/// the host shuts down, a new host opens the same data folder and records a restore baseline
/// ref, then the old seal is released. Fails while shutdown leaves the seal running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_seal_in_flight_at_shutdown_never_touches_the_next_hosts_refs_or_index() {
    use goat2_contracts::{FollowUpMode, ThreadCard, ThreadCreated};
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = goat2_host_testkit::git()
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test"]);
    std::fs::write(repo.join("a.txt"), "v0\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "init"]);
    let cwd = repo.to_string_lossy().into_owned();

    let thread = ThreadId::new("thr-seal-shutdown");
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.engine.cwd = cwd.clone();
    store
        .create(
            &thread,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "seal".into(),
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
    let open_host = |store: crate::store::LaneAStore| {
        Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap()
    };

    let old = open_host(store);
    old.inner
        .forge
        .checkpoints()
        .set_seal_shutdown_wait_for_test(Duration::from_millis(200));
    let (entered, release) = old.inner.forge.checkpoints().arm_seal_pause();
    std::fs::write(repo.join("a.txt"), "old run\n").unwrap();
    let old_run = RunId::new("run-old-host");
    old.inner
        .forge
        .checkpoints()
        .after_run(&thread, &cwd, &old_run);
    tokio::time::timeout(PAUSED_BOUND, entered)
        .await
        .expect("the seal reached its pause")
        .unwrap();
    old.shutdown().await;
    drop(old);

    let (store, _) = crate::store::LaneAStore::open(dir.path())
        .expect("the data folder reopens after the old host shut down");
    let new = open_host(store);
    // The new host's work: the folder changes and a restore baseline ref is recorded.
    std::fs::write(repo.join("a.txt"), "new host\n").unwrap();
    let restored = crate::checkpoint::diff::restored_ref(thread.as_str());
    git(&["update-ref", &restored, "HEAD"]);

    // Release the old seal (a no-op once shutdown stopped it) and give it ample time.
    let _ = release.send(());
    let turn_ref = crate::checkpoint::diff::checkpoint_ref(thread.as_str(), 1);
    let index = dir
        .path()
        .join("threads")
        .join(thread.as_str())
        .join("checkpoints")
        .join("index.json");
    let old_run_sealed = || {
        let refs = git(&["for-each-ref", "--format=%(refname)", "refs/goat"]);
        refs.lines().any(|r| r == turn_ref)
            || !refs.lines().any(|r| r == restored)
            || std::fs::read_to_string(&index)
                .is_ok_and(|text| text.contains("\"ready\"") && text.contains("run-old-host"))
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while std::time::Instant::now() < deadline && !old_run_sealed() {
        // discipline-allow: test-fixed-sleep moved unchanged from core/mod.rs
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let refs = git(&["for-each-ref", "--format=%(refname)", "refs/goat"]);
    assert!(
        !refs.lines().any(|r| r == turn_ref),
        "the old host's seal published a turn ref after the new host opened: {refs}"
    );
    assert!(
        refs.lines().any(|r| r == restored),
        "the old host's seal deleted the new host's restore baseline ref: {refs}"
    );
    let index_text = std::fs::read_to_string(&index).unwrap_or_default();
    assert!(
        !(index_text.contains("\"ready\"") && index_text.contains("run-old-host")),
        "the old host's seal sealed its run in the index: {index_text}"
    );
    new.shutdown().await;
}

/// Lane C review on be147f7 (P1): a file read's key reservation and a command's admission are
/// one atomic step. A command holding the command lock (admitted, still running) makes the read
/// wait and then see its key; reads and saves racing on one key never both get in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_read_reservation_and_a_command_never_both_take_one_key() {
    use crate::api::WsHost;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    store
        .create(
            &ThreadId::new("t"),
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: goat2_contracts::ThreadKind::User,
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
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                bot_work_kind: None,
            },
        )
        .unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let read = |key: &str| serde_json::json!({"type":"workspace_read_file","clientRequestId":key,"cwd":"/w","relativePath":"a.txt"});
    // Order 1: a command is admitted and running under the lock; the read waits for it.
    let held = host.inner.command_lock.lock("test").await;
    let waiting = {
        let host = host.clone();
        tokio::spawn(async move { host.reserve_read("k1", read("k1")).await })
    };
    // discipline-allow: test-fixed-sleep moved unchanged from core/mod.rs
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !waiting.is_finished(),
        "the read waits for the running command"
    );
    host.inner.dedupe.lock().unwrap().insert(
        "k1".into(),
        commands::DedupeEntry {
            args: Some(serde_json::json!("other")),
            rebuilt: None,
            reply: Ok(Default::default()),
            rerun: false,
        },
    );
    drop(held);
    assert_eq!(
        waiting.await.unwrap().unwrap_err().reason,
        "idempotency_conflict"
    );
    // Both orders at once: a read and a save racing on one key, many times.
    for i in 0..50 {
        let key = format!("race-{i}");
        let save: goat2_contracts::ClientFrame = serde_json::from_value(serde_json::json!({
                "type":"workspace_write_file","reqId":"r","clientRequestId":key,"cwd":"/w","threadId":"t",
                "relativePath":"a.txt","contents":"x"}))
            .unwrap();
        let (h1, h2) = (host.clone(), host.clone());
        let k = key.clone();
        let reading = tokio::spawn(async move { h1.reserve_read(&k, read(&k)).await });
        let saving = tokio::spawn(async move { h2.command(save).await });
        let read_in = reading.await.unwrap().is_ok();
        let save_conflict = saving
            .await
            .unwrap()
            .is_err_and(|e| e.reason == "idempotency_conflict");
        assert!(
            read_in == save_conflict,
            "{key}: exactly one of the two got the key"
        );
    }
    host.shutdown().await;
}

/// Host shutdown stops the computer use engine (its drivers, helper services and their children
/// outlived an app replacement before, #4771).
#[tokio::test]
async fn shutdown_stops_the_computer_use_engine() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let app = Arc::new(crate::screen::app_port::fake::FakeApp::new());
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into());
    opts.app_engine = Some(app.clone());
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    assert_eq!(app.shutdowns(), 0);
    host.shutdown().await;
    assert_eq!(app.shutdowns(), 1);
}
