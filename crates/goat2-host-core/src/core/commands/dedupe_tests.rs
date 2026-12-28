use super::*;

#[tokio::test]
async fn onboarding_skipped_main_send_is_refused_before_attachments() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .unwrap();
    host.inner
        .appearance
        .update_preferences(
            serde_json::from_value(
                serde_json::json!({"onboardingStartedAt":"2026-12-05T00:00:00Z"}),
            )
            .unwrap(),
        )
        .unwrap();
    let frame = serde_json::from_value(serde_json::json!({"type":"send_input","reqId":"r","clientRequestId":"onboarding-send","threadId":main.session_thread_id,"text":"hello","mode":"followup","attachments":[{"type":"file","id":"missing","name":"missing.txt","mimeType":"text/plain","sizeBytes":1}]})).unwrap();
    let error = host.command(frame).await.unwrap_err();
    assert_eq!(error.reason, "not_allowed");
    assert!(
        host.inner
            .store
            .read_after(&main.session_thread_id, 0)
            .unwrap()
            .iter()
            .all(|l| !matches!(l.event, LogEvent::InputAccepted(_)))
    );
    host.shutdown().await;
}

#[tokio::test]
async fn onboarding_main_send_compatibility_and_unreadable_preferences() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    for case in [
        "legacy",
        "same",
        "alternate",
        "unreadable",
        "other",
        "history",
    ] {
        let dir = tempfile::tempdir().unwrap();
        if case == "unreadable" {
            std::fs::create_dir_all(dir.path().join("settings")).unwrap();
            std::fs::write(dir.path().join("settings/client.json"), b"not json").unwrap();
        }
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let main = host
            .bots_snapshot()
            .into_iter()
            .find(|b| b.role == goat2_contracts::BotRole::Main)
            .unwrap();
        if case == "history" {
            let first = serde_json::from_value(serde_json::json!({"type":"send_input","reqId":"first","clientRequestId":"first","threadId":main.session_thread_id,"text":"hello","mode":"followup"})).unwrap();
            host.command(first).await.unwrap();
        }
        if case != "legacy" && case != "unreadable" {
            host.inner
                .appearance
                .update_preferences(
                    serde_json::from_value(
                        serde_json::json!({"onboardingStartedAt":"2026-12-05T00:00:00Z"}),
                    )
                    .unwrap(),
                )
                .unwrap();
        }
        if case == "same" || case == "alternate" {
            let mut selection = main.default_model_selection.clone();
            if case == "alternate" {
                selection.model = "another-model".into();
            }
            let update = serde_json::from_value(serde_json::json!({
                "type":"update_bot", "reqId":"update", "clientRequestId":"update",
                "botId":main.bot_id, "defaultModelSelection":selection
            }))
            .unwrap();
            host.command(update).await.unwrap();
        }
        let thread = if case == "other" {
            let start = serde_json::from_value(serde_json::json!({"type":"start_thread","reqId":"start","clientRequestId":"start","kind":"user","cwd":"/tmp","modelSelection":{"instanceId":"codex","model":"test-model"}})).unwrap();
            host.command(start).await.unwrap().thread_id.unwrap()
        } else {
            main.session_thread_id
        };
        let frame = serde_json::from_value(serde_json::json!({"type":"send_input","reqId":"r","clientRequestId":"send","threadId":thread,"text":"hello","mode":"followup"})).unwrap();
        let result = host.command(frame).await;
        // A corrupt client.json is never a welcome in progress: the main bot keeps working.
        if case == "history" {
            assert_eq!(result.unwrap_err().reason, "not_allowed");
        } else {
            assert!(result.is_ok(), "{case}: {result:?}");
        }
        host.shutdown().await;
    }
}

#[tokio::test]
async fn onboarding_interrupted_first_settings_write_does_not_block_main_sends_after_restart() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    let dir = tempfile::tempdir().unwrap();
    let open = || {
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap()
    };
    let host = open();
    host.start(&[]).await.unwrap();
    crate::appearance::store::FAIL_NEXT_CLIENT_WRITE.with(|f| f.set(true));
    let started: goat2_contracts::ClientPreferencesPatch =
        serde_json::from_value(serde_json::json!({"onboardingStartedAt":"2026-12-05T00:00:00Z"}))
            .unwrap();
    assert!(host.inner.appearance.update_preferences(started).is_err());
    host.shutdown().await;
    // Release the thread store's lock before the restart opens it again.
    drop(host);

    let host = open();
    host.start(&[]).await.unwrap();
    assert!(host.inner.appearance.read_preferences().is_ok());
    let main = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .unwrap();
    let frame = serde_json::from_value(serde_json::json!({"type":"send_input","reqId":"r","clientRequestId":"send","threadId":main.session_thread_id,"text":"hello","mode":"followup"})).unwrap();
    let result = host.command(frame).await;
    assert!(result.is_ok(), "{result:?}");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspace_record_scan_has_one_overall_deadline() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let output = goat2_host_testkit::git()
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    std::fs::write(repo.join("README"), "x").unwrap();
    git(&["add", "README"]);
    git(&["commit", "-m", "initial"]);
    let mut stuck_paths = Vec::new();
    for name in ["a-stuck", "b-stuck", "c-stuck"] {
        let path = dir.path().join(name);
        git(&["worktree", "add", "-b", name, path.to_str().unwrap()]);
        // The plain form the host records (canonicalize gives \\?\ verbatim paths on Windows).
        stuck_paths.push(
            goat2_host_worktree::verbatim::plain_path(&path.canonicalize().unwrap()).into_owned(),
        );
    }
    let target = dir.path().join("z-target");
    git(&["worktree", "add", "-b", "target", target.to_str().unwrap()]);
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let (store, _) = LaneAStore::open(&data).unwrap();
    let host = Host::open(
        HostOptions::new(data.clone(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let start = serde_json::from_value(serde_json::json!({"type":"start_thread","reqId":"start","clientRequestId":"scan-start","kind":"user","cwd":repo,"modelSelection":{"instanceId":"codex","model":"test-model"}})).unwrap();
    let id = host.command(start).await.unwrap().thread_id.unwrap();
    let frame = serde_json::from_value(serde_json::json!({"type":"change_thread_workspace","reqId":"scan","clientRequestId":"scan","threadId":id,"workspaceStrategy":{"type":"existing_worktree","worktreePath":target,"branch":"target"}})).unwrap();
    let stuck: Vec<_> = stuck_paths
        .iter()
        .map(|path| goat2_host_worktree::fs_gate::test_hooks::stick(path))
        .collect();
    let task_host = host.clone();
    let mut task = tokio::spawn(async move { task_host.command(frame).await });
    assert!(
        stuck[0].wait_entered(1, Duration::from_secs(10)),
        "first record was never probed"
    );
    let reply = tokio::time::timeout(
        2 * goat2_host_worktree::fs_gate::PROBE_TIMEOUT + Duration::from_secs(3),
        &mut task,
    )
    .await
    .expect("record scan exceeded its overall deadline")
    .unwrap()
    .unwrap_err();
    assert_eq!(reply.reason, "workspace_not_responding", "{reply:?}");
    assert!(reply.retryable);
    drop(stuck);
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspace_target_rejects_unresponsive_with_retryable_error() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("stuck-target");
    std::fs::create_dir(&target).unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let start = serde_json::from_value(serde_json::json!({"type":"start_thread","reqId":"start","clientRequestId":"stuck-start","kind":"user","cwd":dir.path(),"modelSelection":{"instanceId":"codex","model":"test-model"}})).unwrap();
    let id = host.command(start).await.unwrap().thread_id.unwrap();
    let missing = dir.path().join("missing");
    let missing_strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(
        serde_json::json!({"type":"existing_worktree","worktreePath":missing}),
    )
    .unwrap();
    let missing_frame: Command = serde_json::from_value(serde_json::json!({"type":"change_thread_workspace","reqId":"missing","clientRequestId":"phone-missing","threadId":id,"workspaceStrategy":missing_strategy})).unwrap();
    assert_eq!(
        authorize_phone_workspace_change(&host, &missing_frame)
            .await
            .unwrap_err()
            .reason,
        "invalid_request"
    );
    assert_eq!(
        change_thread_workspace(&host, &id, missing_strategy, None, None, false)
            .await
            .unwrap_err()
            .error
            .reason,
        "invalid_request"
    );
    let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(
        serde_json::json!({"type":"existing_worktree","worktreePath":target}),
    )
    .unwrap();
    let frame: Command = serde_json::from_value(serde_json::json!({"type":"change_thread_workspace","reqId":"r","clientRequestId":"phone-r","threadId":id,"workspaceStrategy":strategy})).unwrap();
    let _stuck = goat2_host_worktree::fs_gate::test_hooks::stick(&target);
    let phone = authorize_phone_workspace_change(&host, &frame)
        .await
        .unwrap_err();
    assert_eq!(phone.reason, "workspace_not_responding", "{phone:?}");
    assert!(phone.retryable);
    let local = change_thread_workspace(&host, &id, strategy, None, None, false)
        .await
        .unwrap_err()
        .error;
    assert_eq!(local.reason, "workspace_not_responding", "{local:?}");
    assert!(local.retryable);
    host.shutdown().await;
}

#[tokio::test]
async fn known_workspace_rejects_relative_paths_and_files() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("file");
    std::fs::write(&file, "x").unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    for (key, cwd) in [
        ("directory", dir.path().to_path_buf()),
        ("current", std::env::current_dir().unwrap()),
    ] {
        let frame = serde_json::from_value(serde_json::json!({"type":"start_thread","reqId":key,"clientRequestId":key,"kind":"user","cwd":cwd,"modelSelection":{"instanceId":"codex","model":"test-model"}})).unwrap();
        host.command(frame).await.unwrap();
    }
    assert!(
        crate::forge::ws::inside_known_workspace(&host, dir.path())
            .await
            .unwrap()
    );
    assert!(
        !crate::forge::ws::inside_known_workspace(&host, std::path::Path::new("."))
            .await
            .unwrap()
    );
    assert!(
        !crate::forge::ws::inside_known_workspace(&host, &file)
            .await
            .unwrap()
    );
    host.shutdown().await;
}

#[tokio::test]
async fn matching_thread_checkout_warns_on_resolution_failure_without_paths() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::io::Write;

    #[derive(Clone)]
    struct Capture(Arc<std::sync::Mutex<Vec<u8>>>);
    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let start = serde_json::from_value(serde_json::json!({
        "type":"start_thread", "reqId":"start", "clientRequestId":"warning-test", "kind":"user",
        "modelSelection":{"instanceId":"codex", "model":"test-model"}
    }))
    .unwrap();
    let id = host.command(start).await.unwrap().thread_id.unwrap();
    let capture = Capture(Arc::default());
    let writer = capture.clone();
    let subscriber = tracing::Dispatch::new(
        tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish(),
    );
    for root in [
        dir.path().join("missing-secret-path"),
        dir.path().to_path_buf(),
    ] {
        let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(serde_json::json!({
                "mode":"local", "root":root, "worktreePath":null, "branch":"main", "baseRef":null, "managed":false, "preparation":null
            })).unwrap();
        host.append(
            &id,
            vec![crate::worktree::wiring::workspace_changed(workspace)],
        )
        .unwrap();
        capture.0.lock().unwrap().clear();
        {
            let _guard = tracing::dispatcher::set_default(&subscriber);
            assert!(
                matching_thread_checkout(&host, Some(&id), Some(dir.path()))
                    .await
                    .is_none()
            );
        }
        let output = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        assert!(
            output.contains("could not determine thread checkout"),
            "missing warning: {output}"
        );
        assert!(output.contains(id.as_str()));
        assert!(!output.contains(&root.to_string_lossy().to_string()));
    }
    let other_repo = dir.path().join("other-repo");
    std::fs::create_dir(&other_repo).unwrap();
    assert!(
        goat2_host_testkit::git()
            .current_dir(&other_repo)
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success()
    );
    let workspace: goat2_contracts::ThreadWorkspace = serde_json::from_value(serde_json::json!({
            "mode":"local", "root":other_repo, "worktreePath":null, "branch":"main", "baseRef":null, "managed":false, "preparation":null
        })).unwrap();
    host.append(
        &id,
        vec![crate::worktree::wiring::workspace_changed(workspace)],
    )
    .unwrap();
    capture.0.lock().unwrap().clear();
    {
        let _guard = tracing::dispatcher::set_default(&subscriber);
        assert!(
            matching_thread_checkout(&host, Some(&id), Some(dir.path()))
                .await
                .is_none()
        );
    }
    // Only the warning counts: the host's own startup work may log meanwhile (on Windows the
    // code mode sandbox probe's "probe passed" line lands here now and then).
    let output = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(
        !output.contains("could not determine thread checkout"),
        "an unrelated checkout is not a resolution failure: {output}"
    );
    host.shutdown().await;
}

#[test]
fn every_memory_wire_variant_uses_the_memory_dispatcher() {
    let fixtures = [
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_list_files.json"
        ),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_read_file.json"
        ),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_write_file.json"
        ),
        include_str!("../../../../goat2-contracts/tests/fixtures/client_frame/memory_search.json"),
        include_str!("../../../../goat2-contracts/tests/fixtures/client_frame/memory_forget.json"),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_sync_now.json"
        ),
        include_str!("../../../../goat2-contracts/tests/fixtures/client_frame/memory_compact.json"),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_rebuild_index.json"
        ),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_dream_now.json"
        ),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_cancel_dream.json"
        ),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_dream_pending.json"
        ),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_dream_resolve.json"
        ),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_turn_receipt.json"
        ),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_approve_pending_l1.json"
        ),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_reject_pending_l1.json"
        ),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_list_history_runs.json"
        ),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_revert_run.json"
        ),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_remove_file.json"
        ),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_semantic_action.json"
        ),
        include_str!(
            "../../../../goat2-contracts/tests/fixtures/client_frame/memory_effective_prompt.json"
        ),
    ];
    for fixture in fixtures {
        let frame: Command = serde_json::from_str(fixture).unwrap();
        assert_eq!(execute_part(&frame), 11, "{frame:?}");
    }
}

#[tokio::test]
async fn memory_rebuild_does_not_delay_existing_thread_input() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let start = serde_json::from_value(serde_json::json!({
        "type":"start_thread", "reqId":"start", "clientRequestId":"memory-latency-start",
        "kind":"user", "modelSelection":{"instanceId":"codex", "model":"test-model"}
    }))
    .unwrap();
    let id = host.command(start).await.unwrap().thread_id.unwrap();
    let other_start = serde_json::from_value(serde_json::json!({
            "type":"start_thread", "reqId":"other-start", "clientRequestId":"memory-latency-other-start",
            "kind":"user", "modelSelection":{"instanceId":"codex", "model":"test-model"}
        })).unwrap();
    let other_id = host.command(other_start).await.unwrap().thread_id.unwrap();
    let key = "memory-latency-search";
    let frame: Command = serde_json::from_value(serde_json::json!({
        "type":"memory_rebuild_index", "reqId":"memory", "clientRequestId":key
    }))
    .unwrap();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    MEMORY_TEST_PAUSE.lock().unwrap().insert(
        key.into(),
        MergeTestPause {
            entered: entered_tx,
            release: release_rx,
        },
    );
    let memory_host = host.clone();
    let memory_frame = frame.clone();
    let memory = tokio::spawn(async move { memory_host.command(memory_frame).await });
    tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
        .await
        .unwrap()
        .unwrap();
    let send: Command = serde_json::from_value(serde_json::json!({
        "type":"send_input", "reqId":"send", "clientRequestId":"memory-latency-send",
        "threadId":id, "text":"hello", "mode":"followup"
    }))
    .unwrap();
    let other_send: Command = serde_json::from_value(serde_json::json!({
        "type":"send_input", "reqId":"other-send", "clientRequestId":"memory-latency-other-send",
        "threadId":other_id, "text":"hello other", "mode":"followup"
    }))
    .unwrap();
    let measure = |command| async {
        let started = std::time::Instant::now();
        let result =
            tokio::time::timeout(std::time::Duration::from_millis(500), host.command(command))
                .await;
        (started.elapsed(), result)
    };
    let ((elapsed, outcome), (other_elapsed, other_outcome)) =
        tokio::join!(measure(send), measure(other_send));
    eprintln!("memory contention: send={elapsed:?} other_thread_send={other_elapsed:?}");
    let receipt: Command = serde_json::from_value(serde_json::json!({
        "type":"memory_turn_receipt", "reqId":"receipt", "clientRequestId":"memory-latency-receipt",
        "threadId":id, "turnId":"turn"
    }))
    .unwrap();
    let receipt_started = std::time::Instant::now();
    let receipt =
        tokio::time::timeout(std::time::Duration::from_millis(500), host.command(receipt)).await;
    eprintln!("receipt during rebuild: {:?}", receipt_started.elapsed());
    let conflict: Command = serde_json::from_value(serde_json::json!({
        "type":"memory_search", "reqId":"conflict", "clientRequestId":key, "query":"different"
    }))
    .unwrap();
    let conflict = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        host.command(conflict),
    )
    .await;
    let retry_host = host.clone();
    let retry = tokio::spawn(async move { retry_host.command(frame).await });
    let _ = release_tx.send(());
    let first = memory.await.unwrap();
    let repeated = retry.await.unwrap();
    assert!(
        outcome.is_ok(),
        "input was blocked by the memory command for 500ms"
    );
    outcome.unwrap().unwrap();
    other_outcome.unwrap().unwrap();
    receipt.unwrap().unwrap();
    assert_eq!(
        conflict.unwrap().unwrap_err().reason,
        "idempotency_conflict"
    );
    match (first, repeated) {
        (Ok(_), Ok(value)) => assert_eq!(value.deduped, Some(true)),
        (Err(first), Err(repeated)) => assert_eq!(first.reason, repeated.reason),
        other => panic!("retry did not share the original result: {other:?}"),
    }
    let lines = host.store().read_after(&id, 0).unwrap();
    assert!(lines.iter().any(|line| matches!(&line.event,
            LogEvent::InputAccepted(input) if input.client_request_id == "memory-latency-send")));
    host.shutdown().await;
}

#[tokio::test]
async fn fleet_update_check_does_not_delay_existing_thread_input() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let start = serde_json::from_value(serde_json::json!({
        "type":"start_thread", "reqId":"start", "clientRequestId":"fleet-latency-start",
        "kind":"user", "modelSelection":{"instanceId":"codex", "model":"test-model"}
    }))
    .unwrap();
    let id = host.command(start).await.unwrap().thread_id.unwrap();
    let other_start = serde_json::from_value(serde_json::json!({
        "type":"start_thread", "reqId":"other-start", "clientRequestId":"fleet-latency-other-start",
        "kind":"user", "modelSelection":{"instanceId":"codex", "model":"test-model"}
    }))
    .unwrap();
    let other_id = host.command(other_start).await.unwrap().thread_id.unwrap();
    let key = "fleet-latency-search";
    let frame: Command = serde_json::from_value(serde_json::json!({
            "type":"fleet_update_check", "reqId":"memory", "clientRequestId":key, "hosts":["missing-test-host"]
        }))
        .unwrap();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    MEMORY_TEST_PAUSE.lock().unwrap().insert(
        key.into(),
        MergeTestPause {
            entered: entered_tx,
            release: release_rx,
        },
    );
    let memory_host = host.clone();
    let memory_frame = frame.clone();
    let memory = tokio::spawn(async move { memory_host.command(memory_frame).await });
    tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
        .await
        .unwrap()
        .unwrap();
    let send: Command = serde_json::from_value(serde_json::json!({
        "type":"send_input", "reqId":"send", "clientRequestId":"fleet-latency-send",
        "threadId":id, "text":"hello", "mode":"followup"
    }))
    .unwrap();
    let other_send: Command = serde_json::from_value(serde_json::json!({
        "type":"send_input", "reqId":"other-send", "clientRequestId":"fleet-latency-other-send",
        "threadId":other_id, "text":"hello other", "mode":"followup"
    }))
    .unwrap();
    let measure = |command| async {
        let started = std::time::Instant::now();
        let result =
            tokio::time::timeout(std::time::Duration::from_millis(500), host.command(command))
                .await;
        (started.elapsed(), result)
    };
    let ((elapsed, outcome), (other_elapsed, other_outcome)) =
        tokio::join!(measure(send), measure(other_send));
    eprintln!("memory contention: send={elapsed:?} other_thread_send={other_elapsed:?}");
    let receipt: Command = serde_json::from_value(serde_json::json!({
        "type":"memory_turn_receipt", "reqId":"receipt", "clientRequestId":"fleet-latency-receipt",
        "threadId":id, "turnId":"turn"
    }))
    .unwrap();
    let receipt_started = std::time::Instant::now();
    let receipt =
        tokio::time::timeout(std::time::Duration::from_millis(500), host.command(receipt)).await;
    eprintln!("receipt during rebuild: {:?}", receipt_started.elapsed());
    let conflict: Command = serde_json::from_value(serde_json::json!({
        "type":"memory_search", "reqId":"conflict", "clientRequestId":key, "query":"different"
    }))
    .unwrap();
    let conflict = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        host.command(conflict),
    )
    .await;
    let retry_host = host.clone();
    let retry = tokio::spawn(async move { retry_host.command(frame).await });
    let _ = release_tx.send(());
    let first = memory.await.unwrap();
    let repeated = retry.await.unwrap();
    assert!(
        outcome.is_ok(),
        "input was blocked by the memory command for 500ms"
    );
    outcome.unwrap().unwrap();
    other_outcome.unwrap().unwrap();
    receipt.unwrap().unwrap();
    assert_eq!(
        conflict.unwrap().unwrap_err().reason,
        "idempotency_conflict"
    );
    match (first, repeated) {
        (Ok(_), Ok(value)) => assert_eq!(value.deduped, Some(true)),
        (Err(first), Err(repeated)) => assert_eq!(first.reason, repeated.reason),
        other => panic!("retry did not share the original result: {other:?}"),
    }
    let lines = host.store().read_after(&id, 0).unwrap();
    assert!(lines.iter().any(|line| matches!(&line.event,
            LogEvent::InputAccepted(input) if input.client_request_id == "fleet-latency-send")));
    host.shutdown().await;
}

#[tokio::test]
async fn memory_receipt_and_retry_during_cancelled_rebuild() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let key = "rebuild-cancellation-test";
    let frame: Command = serde_json::from_value(serde_json::json!({
        "type":"memory_rebuild_index", "reqId":"rebuild", "clientRequestId":key
    }))
    .unwrap();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    MEMORY_TEST_PAUSE.lock().unwrap().insert(
        key.into(),
        MergeTestPause {
            entered: entered_tx,
            release: release_rx,
        },
    );
    let first_host = host.clone();
    let first_frame = frame.clone();
    let first = tokio::spawn(async move { first_host.command(first_frame).await });
    tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
        .await
        .unwrap()
        .unwrap();
    let receipt: Command = serde_json::from_value(serde_json::json!({
        "type":"memory_turn_receipt", "reqId":"receipt", "clientRequestId":"receipt-while-rebuild",
        "threadId":"receipt-thread", "turnId":"turn"
    }))
    .unwrap();
    let now = std::time::Instant::now();
    let receipt =
        tokio::time::timeout(std::time::Duration::from_millis(500), host.command(receipt)).await;
    eprintln!("receipt during rebuild: {:?}", now.elapsed());
    first.abort();
    let _ = first.await;
    let retry_host = host.clone();
    let mut retry = tokio::spawn(async move { retry_host.command(frame).await });
    let premature = tokio::time::timeout(std::time::Duration::from_millis(100), &mut retry).await;
    let released = release_tx.send(());
    assert!(receipt.is_ok(), "receipt blocked by rebuild");
    receipt.unwrap().unwrap();
    assert!(
        premature.is_err(),
        "retry ran before the original rebuild completed"
    );
    assert!(released.is_ok(), "rebuild was cancelled with its caller");
    let reply = tokio::time::timeout(std::time::Duration::from_secs(10), retry)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(reply.deduped, Some(true));
    host.shutdown().await;
}

#[test]
fn start_reservations_survive_cache_pressure_and_expire_only_after_settlement() {
    let mut cache = DedupeCache::with_capacity(2);
    let args = serde_json::json!({"type":"start_thread"});
    assert!(cache.reserve_start("one".into(), args.clone()));
    assert!(cache.reserve_start("two".into(), args.clone()));
    assert!(!cache.reserve_start("three".into(), args.clone()));
    for i in 0..10 {
        cache.insert(
            format!("other-{i}"),
            DedupeEntry {
                args: Some(args.clone()),
                rebuilt: None,
                reply: Ok(CommandValue::default()),
                rerun: false,
            },
        );
    }
    assert!(cache.get("one").is_some());
    assert!(cache.get("two").is_some());
    let entry = DedupeEntry {
        args: Some(args.clone()),
        rebuilt: None,
        reply: Ok(CommandValue::default()),
        rerun: false,
    };
    cache.insert("one".into(), entry);
    assert!(!cache.reserve_start("three".into(), args.clone()));
    cache.starts.get_mut("one").unwrap().0 =
        Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
    assert!(cache.get("one").is_none());
    assert!(cache.reserve_start("three".into(), args));
    assert!(cache.get("two").is_some());
}

#[tokio::test]
async fn start_remote_lost_reply_remains_reconcilable() {
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let args = serde_json::json!({"type":"start_thread", "machine":{"nodeId":"peer"}});
    assert!(
        host.inner
            .dedupe
            .lock()
            .unwrap()
            .reserve_start("key".into(), args.clone())
    );
    let lost = Err(Refused::passing(
        Reason::UnknownOutcome,
        "remote reply lost",
    ));
    assert_eq!(
        remember(&host, "key".into(), args.clone(), lost, false, false)
            .unwrap_err()
            .reason,
        "unknown_outcome"
    );
    let entry = host.inner.dedupe.lock().unwrap().get("key").unwrap();
    assert!(entry.rerun);
    assert_eq!(entry.args.as_ref(), Some(&args));
    let success = Ok(CommandValue {
        thread_id: Some(ThreadId::new("remote-thread")),
        ..Default::default()
    });
    remember(&host, "key".into(), args, success, false, false).unwrap();
    let entry = host.inner.dedupe.lock().unwrap().get("key").unwrap();
    assert!(!entry.rerun);
    assert_eq!(
        entry.reply.unwrap().thread_id,
        Some(ThreadId::new("remote-thread"))
    );
    host.shutdown().await;
}

#[tokio::test]
async fn detached_start_survives_disconnected_caller_and_joins_retry() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    for worktree in [false, true] {
        let key = if worktree {
            "detached-worktree"
        } else {
            "detached-plain"
        };
        let mut json = serde_json::json!({"type":"start_thread", "reqId":"first", "clientRequestId":key,
                "kind":"user", "modelSelection":{"instanceId":"codex", "model":"test-model"}});
        if worktree {
            json["workspaceStrategy"] =
                serde_json::json!({"type":"worktree", "baseRef":"main", "startFromOrigin":false});
        }
        let frame: Command = serde_json::from_value(json.clone()).unwrap();
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        START_TEST_PAUSE.lock().unwrap().insert(
            key.into(),
            MergeTestPause {
                entered: entered_tx,
                release: release_rx,
            },
        );
        let first_host = host.clone();
        let first_frame = frame.clone();
        let first = tokio::spawn(async move { first_host.command(first_frame).await });
        tokio::time::timeout(std::time::Duration::from_secs(10), entered_rx)
            .await
            .unwrap()
            .unwrap();
        first.abort();
        let _ = first.await;
        json["title"] = serde_json::json!("different");
        let conflict: Command = serde_json::from_value(json).unwrap();
        assert_eq!(
            host.command(conflict).await.unwrap_err().reason,
            "idempotency_conflict"
        );
        let other: Command = serde_json::from_value(
            serde_json::json!({"type":"list_worktrees", "reqId":"other", "clientRequestId":key}),
        )
        .unwrap();
        assert_eq!(
            host.command(other).await.unwrap_err().reason,
            "idempotency_conflict"
        );
        let retry_host = host.clone();
        let retry_frame = frame.clone();
        let retry = tokio::spawn(async move { retry_host.command(retry_frame).await });
        release_tx.send(()).unwrap();
        let reply = tokio::time::timeout(std::time::Duration::from_secs(10), retry)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(reply.deduped, Some(true));
        let id = reply.thread_id.unwrap();
        let replay = host.command(frame).await.unwrap();
        assert_eq!(replay.thread_id.as_ref(), Some(&id));
        assert_eq!(replay.deduped, Some(true));
        assert_eq!(
            host.store().cards().iter().filter(|c| c.id == id).count(),
            1
        );
    }
    assert_eq!(host.store().cards().len(), 2);
    host.shutdown().await;
}

#[tokio::test]
async fn local_thread_guard_blocks_git_and_preserves_local_and_project_operations() {
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let output = goat2_host_testkit::git()
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.invalid"]);
    let file = repo.join("file.txt");
    std::fs::write(&file, b"original\n").unwrap();
    git(&["add", "file.txt"]);
    git(&["commit", "-qm", "initial"]);
    std::fs::write(&file, b"changed\n").unwrap();
    let before = git(&["rev-parse", "HEAD"]);

    let data = dir.path().join("data");
    let (store, _) = LaneAStore::open(&data).unwrap();
    let local = ThreadId::new("local-thread");
    let example: ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    let mut engine = example.engine;
    engine.cwd = repo.to_string_lossy().into_owned();
    store
        .create(
            &local,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "local".into(),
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
                engine,
                follow_up_mode: FollowUpMode::Followup,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let host = Host::open(
        HostOptions::new(
            data.clone(),
            1,
            "token".into(),
            repo.to_string_lossy().into_owned(),
        ),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.set_machine_for_test(goat2_contracts::MachineRef {
        node_id: "local-node".into(),
        name: "Local".into(),
    });
    let save = |key: &str, thread: Option<&str>, machine: Option<&str>| {
        let mut frame = serde_json::json!({"type":"workspace_write_file", "reqId":"r",
                "clientRequestId":key, "cwd":repo.to_str().unwrap(), "relativePath":"file.txt", "contents":key});
        if let Some(thread) = thread {
            frame["threadId"] = thread.into();
        }
        if let Some(machine) = machine {
            frame["machine"] = serde_json::json!({"nodeId":machine, "name":"Other"});
        }
        serde_json::from_value::<Command>(frame).unwrap()
    };
    for frame in [
        save("foreign-write", Some("other-machine"), None),
        save("foreign-machine", Some(local.as_str()), Some("remote-node")),
    ] {
        let refusal = host.command(frame).await.unwrap_err();
        assert_eq!(refusal.reason, "thread_not_found");
        assert_eq!(std::fs::read(&file).unwrap(), b"changed\n");
    }
    host.command(save("local-write", Some(local.as_str()), None))
        .await
        .unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), b"local-write");
    let missing_thread = serde_json::json!({"type":"workspace_write_file", "reqId":"r",
            "clientRequestId":"project-write", "cwd":repo.to_str().unwrap(),
            "relativePath":"file.txt", "contents":"project-write"});
    assert!(serde_json::from_value::<Command>(missing_thread).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"local-write");
    std::fs::write(&file, b"changed\n").unwrap();
    let frame = |key: &str, thread: Option<&str>| {
        let mut value = serde_json::json!({
            "type":"git_run_action", "reqId":"r", "clientRequestId":key,
            "cwd":repo.to_str().unwrap(), "action":"commit", "commitMessage":"changed"
        });
        if let Some(thread) = thread {
            value["threadId"] = thread.into();
        } else {
            // DF1 e1e5e6d21f: a cwd-only Git write names its intent.
            value["cwdOnlyIntent"] = "project".into();
        }
        serde_json::from_value::<Command>(value).unwrap()
    };
    let refusal = host
        .command(frame("remote", Some("other-machine")))
        .await
        .unwrap_err();
    assert_eq!(refusal.reason, "thread_not_found");
    assert_eq!(std::fs::read(&file).unwrap(), b"changed\n");
    assert_eq!(git(&["rev-parse", "HEAD"]), before);
    let conflict = host
        .command(frame("remote", Some(local.as_str())))
        .await
        .unwrap_err();
    assert_eq!(conflict.reason, "idempotency_conflict");
    assert_eq!(git(&["rev-parse", "HEAD"]), before);
    host.command(frame("local", Some(local.as_str())))
        .await
        .unwrap();
    assert_ne!(git(&["rev-parse", "HEAD"]), before);

    std::fs::write(&file, b"project\n").unwrap();
    let local_head = git(&["rev-parse", "HEAD"]);
    host.command(frame("project", None)).await.unwrap();
    assert_ne!(git(&["rev-parse", "HEAD"]), local_head);
}

#[tokio::test]
async fn omitted_start_stores_default_over_legacy_options_and_launch_args() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let start = |key: &str| {
        serde_json::from_value(serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":key,"kind":"user","modelSelection":{"instanceId":"codex","model":"m"}})).unwrap()
    };
    let options_id = host
        .command(start("options-start"))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let launch_id = host
        .command(start("launch-start"))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let assert_mode = |id: &ThreadId, expected: bool, card_detector: bool| {
        let card = host.store().card(id).unwrap();
        assert_eq!(
            card.engine.interaction_mode,
            Some(goat2_contracts::ProviderInteractionMode::Default)
        );
        assert_eq!(super::super::is_plan_mode_card(&card), card_detector);
        assert_eq!(host.is_thread_in_plan_mode(id), expected);
        assert_eq!(
            host.serve_card(card).interaction_mode.unwrap().as_str(),
            if expected { "plan" } else { "default" }
        );
    };
    assert_mode(&options_id, false, false);
    let incoming = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"incoming-legacy-plan","kind":"user","modelSelection":{"instanceId":"codex","model":"m","options":[{"id":"mode","value":"plan"}]}});
    let incoming_id = host
        .command(serde_json::from_value(incoming).unwrap())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_mode(&incoming_id, false, false);
    let remove_incoming = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":"remove-incoming-plan","threadId":incoming_id,"modelSelection":{"instanceId":"codex","model":"m","options":[]}});
    host.command(serde_json::from_value(remove_incoming).unwrap())
        .await
        .unwrap();
    assert_mode(&incoming_id, false, false);
    for (key, opts, expected) in [
        (
            "add-plan",
            serde_json::json!([{"id":"mode","value":"plan"}]),
            false,
        ),
        ("remove-plan", serde_json::json!([]), false),
    ] {
        let cmd = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":key,"threadId":options_id,"modelSelection":{"instanceId":"codex","model":"m","options":opts}});
        host.command(serde_json::from_value(cmd).unwrap())
            .await
            .unwrap();
        assert_mode(&options_id, expected, expected);
    }
    for (value, expected) in [
        ("--permission-mode plan", false),
        ("--permission-mode default", false),
    ] {
        let instance = host.inner.providers.instance("codex").unwrap();
        let patch = goat2_contracts::ProviderConfigPatch(std::collections::BTreeMap::from([(
            "launchArgs".into(),
            Some(value.into()),
        )]));
        host.inner
            .providers
            .set_instance(&host, instance, &patch, &[])
            .unwrap();
        assert_mode(&launch_id, expected, false);
    }
}

#[tokio::test]
async fn legacy_runtime_plan_log_replays_and_changes_back_to_default() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let thread_dir = dir.path().join("threads/legacy-runtime");
    std::fs::create_dir_all(&thread_dir).unwrap();
    std::fs::write(
        thread_dir.join("goat.jsonl"),
        include_str!("../../../../goat2-host/tests/fixtures/legacy_plan_runtime.jsonl"),
    )
    .unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions {
            plan_mode_enabled: true,
            ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
        },
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let id = ThreadId::new("legacy-runtime");
    let card = host.store().card(&id).unwrap();
    assert!(super::super::is_plan_mode_card(&card));
    assert!(host.is_thread_in_plan_mode(&id));
    let mut supplied = card.clone();
    supplied.engine.interaction_mode = Some(goat2_contracts::ProviderInteractionMode::Default);
    assert_eq!(
        host.serve_card(supplied).interaction_mode.unwrap().as_str(),
        "default"
    );
    assert_eq!(
        host.serve_card(card).interaction_mode.unwrap().as_str(),
        "plan"
    );
    let change = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":"runtime-default","threadId":id,"runtimeMode":"full-access"});
    host.command(serde_json::from_value(change).unwrap())
        .await
        .unwrap();
    let card = host.store().card(&id).unwrap();
    assert!(card.engine.interaction_mode.is_none());
    assert!(!super::super::is_plan_mode_card(&card));
    assert!(!host.is_thread_in_plan_mode(&id));
    assert_eq!(
        host.serve_card(card).interaction_mode.unwrap().as_str(),
        "default"
    );
}

#[tokio::test]
async fn plan_mode_off_by_default_refuses_plan_and_serves_saved_plan_threads_as_default() {
    // Owner 2026-12-05: Plan mode is off. The default host refuses Plan from any client, accepts an explicit
    // default (what current clients send) and omission, and a thread saved in Plan loads and runs as default.
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;
    let plan_capable = || {
        let fake = FakeEngine::new(FakeScript::default());
        fake.set_supports_plan_mode(true);
        fake.set_probe(Ok(serde_json::from_value(serde_json::json!({"installed":true,"version":"1.0.0","status":"ready","auth":{"status":"authenticated","type":"chatgpt"},"models":[],"checkedAt":"2026-11-29T00:00:00Z"})).unwrap()));
        fake
    };
    let dir = tempfile::tempdir().unwrap();
    let saved = {
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        opts.plan_mode_enabled = true;
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(plan_capable()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let start = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"saved-plan","kind":"user","interactionMode":"plan","modelSelection":{"instanceId":"codex","model":"m"}});
        let thread = host
            .command(serde_json::from_value(start).unwrap())
            .await
            .unwrap()
            .thread_id
            .unwrap();
        assert!(host.is_thread_in_plan_mode(&thread));
        host.shutdown().await;
        thread
    };
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    assert!(!opts.plan_mode_enabled);
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(plan_capable()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    assert_eq!(
        host.store().card(&saved).unwrap().engine.interaction_mode,
        Some(goat2_contracts::ProviderInteractionMode::Plan)
    );
    assert!(!host.is_thread_in_plan_mode(&saved));
    assert_eq!(
        host.serve_card(host.store().card(&saved).unwrap())
            .interaction_mode
            .unwrap()
            .as_str(),
        "default"
    );
    let start = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"start", "kind":"user", "modelSelection":{"instanceId":"codex","model":"m"}});
    let thread = host
        .command(serde_json::from_value(start.clone()).unwrap())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let mut explicit_default = start.clone();
    explicit_default["clientRequestId"] = serde_json::json!("start-default");
    explicit_default["interactionMode"] = serde_json::json!("default");
    let default_thread = host
        .command(serde_json::from_value(explicit_default).unwrap())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert!(!host.is_thread_in_plan_mode(&default_thread));
    let mut plan = start.clone();
    plan["clientRequestId"] = serde_json::json!("start-plan");
    plan["interactionMode"] = serde_json::json!("plan");
    let refused = host
        .command(serde_json::from_value(plan).unwrap())
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "not_allowed");
    assert_eq!(refused.message, "Plan mode is not enabled");
    for target in [&thread, &saved] {
        let change = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":format!("plan-{target}"),"threadId":target,"interactionMode":"plan"});
        let refused = host
            .command(serde_json::from_value(change).unwrap())
            .await
            .unwrap_err();
        assert_eq!(refused.reason, "not_allowed");
        let change = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":format!("default-{target}"),"threadId":target,"interactionMode":"default"});
        host.command(serde_json::from_value(change).unwrap())
            .await
            .unwrap();
        assert!(!host.is_thread_in_plan_mode(target));
    }
    host.shutdown().await;
}

#[tokio::test]
async fn plan_probe_does_not_block_unrelated_start() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.plan_mode_enabled = true;
    let fake = FakeEngine::new(FakeScript::default());
    fake.set_supports_plan_mode(true);
    fake.set_probe(Ok(serde_json::from_value(serde_json::json!({"installed":true,"version":"1.0.0","status":"ready","auth":{"status":"authenticated","type":"chatgpt"},"models":[],"checkedAt":"2026-11-29T00:00:00Z"})).unwrap()));
    let hold = fake.hold_probes();
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let plan_host = host.clone();
    let plan = tokio::spawn(async move {
        let request = serde_json::json!({"type":"start_thread", "reqId":"r", "clientRequestId":"held-plan", "kind":"user", "interactionMode":"plan", "modelSelection":{"instanceId":"codex","model":"m"}});
        plan_host
            .command(serde_json::from_value(request).unwrap())
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while fake.probes() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("probe started");
    let request = serde_json::json!({"type":"start_thread", "reqId":"r", "clientRequestId":"unrelated", "kind":"user", "modelSelection":{"instanceId":"codex","model":"m"}});
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        host.command(serde_json::from_value(request).unwrap()),
    )
    .await;
    hold.release();
    assert!(
        result
            .expect("unrelated command progresses while probe is held")
            .is_ok()
    );
    assert!(plan.await.unwrap().is_ok());
    host.shutdown().await;
}

#[tokio::test]
async fn remote_start_with_interaction_mode_requires_a_remote_connection() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.plan_mode_enabled = true;
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    for mode in ["default", "plan"] {
        let request = serde_json::json!({"type":"start_thread", "reqId":"r", "clientRequestId":format!("remote-{mode}"), "kind":"user", "machine":{"nodeId":"remote","name":"Remote"}, "interactionMode":mode, "modelSelection":{"instanceId":"codex","model":"m", "options":[{"id":"mode","value":"plan"}]}});
        let err = host
            .command(serde_json::from_value(request).unwrap())
            .await
            .unwrap_err();
        assert_eq!(err.reason, "not_available", "{mode}: {err:?}");
        assert!(
            err.message.contains("not connected right now"),
            "{mode}: {err:?}"
        );
    }
}

#[tokio::test]
async fn interaction_mode_enabled_changes_durable_and_served_state() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.plan_mode_enabled = true;
    let fake = FakeEngine::new(FakeScript::default());
    fake.set_supports_plan_mode(true);
    let fake_control = fake.clone();
    fake.set_probe(Ok(serde_json::from_value(serde_json::json!({"installed":true,"version":"1.0.0","status":"ready","auth":{"status":"authenticated","type":"chatgpt"},"models":[],"checkedAt":"2026-11-29T00:00:00Z"})).unwrap()));
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    assert_eq!(fake_control.probes(), 0);
    let start = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"start-plan","kind":"user","interactionMode":"plan","modelSelection":{"instanceId":"codex","model":"m"}});
    let thread = host
        .command(serde_json::from_value(start).unwrap())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let mut child = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"child","kind":"worker","parent":thread,"modelSelection":{"instanceId":"codex","model":"m","options":[{"id":"mode","value":"default"}]}});
    let child_id = host
        .command(serde_json::from_value(child.clone()).unwrap())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert!(host.is_thread_in_plan_mode(&child_id));
    child["clientRequestId"] = serde_json::json!("child-explicit-default");
    child["interactionMode"] = serde_json::json!("default");
    assert!(
        host.command(serde_json::from_value(child).unwrap())
            .await
            .is_err()
    );
    let side = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"side","kind":"user","sideChatOf":thread,"modelSelection":{"instanceId":"codex","model":"other"}});
    let side_id = host
        .command(serde_json::from_value(side).unwrap())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert!(!host.is_thread_in_plan_mode(&side_id));
    let mut mode_wakeups = host.subscribe_secret_events();
    for mode in ["plan", "default", "plan"] {
        if mode != "plan"
            || host.store().card(&thread).unwrap().engine.interaction_mode
                != Some(goat2_contracts::ProviderInteractionMode::Plan)
        {
            let change = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":format!("change-{mode}"),"threadId":thread,"interactionMode":mode});
            host.command(serde_json::from_value(change).unwrap())
                .await
                .unwrap();
            assert_eq!(mode_wakeups.try_recv().unwrap(), Some(thread.clone()));
        }
        let card = host.store().card(&thread).unwrap();
        assert_eq!(
            card.engine.interaction_mode.as_ref().unwrap().as_str(),
            mode
        );
        assert_eq!(
            host.serve_card(card)
                .interaction_mode
                .as_ref()
                .unwrap()
                .as_str(),
            mode
        );
        assert_eq!(host.is_thread_in_plan_mode(&thread), mode == "plan");
    }
    let default_parent = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"default-parent","kind":"user","interactionMode":"default","modelSelection":{"instanceId":"codex","model":"m","options":[{"id":"mode","value":"plan"}]}});
    let default_parent = host
        .command(serde_json::from_value(default_parent).unwrap())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert!(!host.is_thread_in_plan_mode(&default_parent));
    let legacy_child = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"legacy-plan-child","kind":"worker","parent":default_parent,"modelSelection":{"instanceId":"codex","model":"m","options":[{"id":"mode","value":"plan"}]}});
    let legacy_child = host
        .command(serde_json::from_value(legacy_child).unwrap())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert!(!host.is_thread_in_plan_mode(&legacy_child));
    fake_control.set_supports_plan_mode(false);
    let default = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":"change-unsupported-default","threadId":thread,"interactionMode":"default"});
    host.command(serde_json::from_value(default).unwrap())
        .await
        .unwrap();
    let plan = serde_json::json!({"type":"change_thread","reqId":"r","clientRequestId":"change-unsupported-plan","threadId":thread,"interactionMode":"plan"});
    assert!(
        host.command(serde_json::from_value(plan).unwrap())
            .await
            .is_err()
    );
    assert!(!host.is_thread_in_plan_mode(&thread));
}

#[tokio::test]
async fn interaction_mode_pi_legacy_options_default_but_explicit_plan_is_refused() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::EngineFactory;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.plan_mode_enabled = true;
    let factories = std::collections::BTreeMap::from([(
        "pi".to_owned(),
        Arc::new(FakeEngine::new(FakeScript::default())) as Arc<dyn EngineFactory>,
    )]);
    let host = Host::open_with_factories(
        opts,
        Arc::new(store),
        factories,
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let mut request = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"pi-legacy","kind":"user","modelSelection":{"instanceId":"pi","model":"m","options":[{"id":"mode","value":"plan"}]}});
    let thread = host
        .command(serde_json::from_value(request.clone()).unwrap())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert!(!host.is_thread_in_plan_mode(&thread));
    request["clientRequestId"] = serde_json::json!("pi-explicit");
    request["interactionMode"] = serde_json::json!("plan");
    assert!(
        host.command(serde_json::from_value(request).unwrap())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn inventory_read_reserves_without_caching_a_reply() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let frame: Command = serde_json::from_value(serde_json::json!({
        "type":"list_worktrees", "reqId":"r", "clientRequestId":"inventory-key"
    }))
    .unwrap();
    // P5-W: the read answers now (no project: an empty inventory); its key is still only
    // reserved, never a cached reply.
    let answer = host.command(frame).await.unwrap();
    assert!(
        answer
            .worktree_inventory
            .is_some_and(|i| i.worktrees.is_empty())
    );
    let entry = host
        .inner
        .dedupe
        .lock()
        .unwrap()
        .get("inventory-key")
        .unwrap();
    assert!(entry.rerun);
    assert!(
        entry.reply.is_ok(),
        "reads must not retain the refusal as a cached reply"
    );
}

#[tokio::test]
async fn computer_use_apps_read_reserves_key_without_caching_the_refusal() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let frame: Command = serde_json::from_value(serde_json::json!({
        "type":"list_computer_use_apps", "reqId":"r", "clientRequestId":"apps-key", "threadId":"t"
    }))
    .unwrap();
    for _ in 0..2 {
        assert_eq!(
            host.command(frame.clone()).await.unwrap_err().reason,
            "not_available"
        );
        let entry = host.inner.dedupe.lock().unwrap().get("apps-key").unwrap();
        assert!(entry.rerun);
        assert!(entry.reply.is_ok(), "a read must not cache its refusal");
    }
}

/// C5-36 review P1: a start recovered from the log after a restart matches a resend only when
/// its attachments are the same too.
#[test]
fn a_recovered_start_matches_only_the_same_attachments() {
    let file = |id: &str| -> goat2_contracts::ChatAttachment {
        serde_json::from_value(serde_json::json!({"type":"file","id":id,"name":"n.txt",
                "mimeType":"text/plain","sizeBytes":3}))
        .unwrap()
    };
    let entry = |files: Vec<goat2_contracts::ChatAttachment>| DedupeEntry {
        args: None,
        rebuilt: Some(RebuiltInput {
            thread_id: "t".into(),
            text: "hi".into(),
            attachments: files,
            context_records: Vec::new(),
            first_input: true,
            project_id: None,
            model_override: None,
            quoted_message: None,
        }),
        reply: Ok(CommandValue::default()),
        rerun: false,
    };
    let start = |files: Option<Vec<goat2_contracts::ChatAttachment>>| -> Command {
        let mut v = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"k",
                "kind":"user","text":"hi"});
        if let Some(files) = files {
            v["attachments"] = serde_json::to_value(files).unwrap();
        }
        serde_json::from_value(v).unwrap()
    };
    let args = serde_json::Value::Null;
    assert!(entry(vec![]).matches(&start(None), &args));
    assert!(entry(vec![]).matches(&start(Some(vec![])), &args));
    assert!(!entry(vec![]).matches(&start(Some(vec![file("a")])), &args));
    assert!(entry(vec![file("a")]).matches(&start(Some(vec![file("a")])), &args));
    assert!(!entry(vec![file("a")]).matches(&start(Some(vec![file("b")])), &args));
    assert!(!entry(vec![file("a")]).matches(&start(None), &args));
}

/// A first attempt can have gone out before this host knew quotes, with the quote written into the
/// text. Its retry in the new form is the same message; another quote or text is not.
#[test]
fn a_recovered_send_matches_its_quote_in_either_form() {
    let quote = |excerpt: &str| serde_json::json!({ "excerpt": excerpt, "messageId": "m1" });
    let entry = |text: &str, quoted: Option<serde_json::Value>| DedupeEntry {
        args: None,
        rebuilt: Some(RebuiltInput {
            thread_id: "t".into(),
            text: text.into(),
            attachments: Vec::new(),
            context_records: Vec::new(),
            first_input: false,
            project_id: None,
            model_override: None,
            quoted_message: quoted.map(|q| serde_json::from_value(q).unwrap()),
        }),
        reply: Ok(CommandValue::default()),
        rerun: false,
    };
    let send = |text: &str, quoted: Option<serde_json::Value>| -> Command {
        let mut v = serde_json::json!({"type":"send_input","reqId":"r","clientRequestId":"k",
                "threadId":"t","text":text,"mode":"followup"});
        if let Some(quoted) = quoted {
            v["quotedMessage"] = quoted;
        }
        serde_json::from_value(v).unwrap()
    };
    let args = serde_json::Value::Null;
    let same = |entry: DedupeEntry, frame: Command| entry.matches(&frame, &args);
    let old = "> one\n\nwhy?";
    assert!(same(
        entry("why?", Some(quote("one"))),
        send("why?", Some(quote("one")))
    ));
    assert!(same(entry(old, None), send("why?", Some(quote("one")))));
    assert!(same(entry("why?", Some(quote("one"))), send(old, None)));
    // A command went out bare in both forms.
    assert!(same(
        entry("/goal pause", None),
        send("/goal pause", Some(quote("one")))
    ));
    let mut part = quote("one");
    part["selectedText"] = "the part".into();
    assert!(same(
        entry("> the part\n\nwhy?", None),
        send("why?", Some(part))
    ));
    // The host names the chat a rerouted message was typed in.
    let mut routed = quote("one");
    routed["sourceThreadId"] = "typed-in".into();
    assert!(same(
        entry("why?", Some(routed)),
        send("why?", Some(quote("one")))
    ));

    assert!(!same(
        entry("why?", Some(quote("one"))),
        send("why?", Some(quote("two")))
    ));
    assert!(!same(entry("why?", Some(quote("one"))), send("why?", None)));
    assert!(!same(entry(old, None), send("why?", Some(quote("two")))));
    assert!(!same(entry(old, None), send("how?", Some(quote("one")))));
}

/// Debug async frames on the command path hold CommandValue by value about 180 times
/// (handle_merge_back_inner alone ~48 slots), so its size sets how deep merge_test and the
/// merge_back_* tests can go on the default 2 MiB test-thread stack (18ff42c6090 at 11,744 B
/// and the remote start at 11,488 B both overflowed). Box new large struct payloads instead of
/// raising this bound or the test stack.
#[test]
fn command_value_stays_small_enough_for_the_debug_command_stack() {
    let size = std::mem::size_of::<CommandValue>();
    println!("CommandValue: {size} bytes");
    assert!(
        size <= 8_192,
        "CommandValue grew to {size} bytes; box the new large Option<struct> field"
    );
}

/// Lane C review on be147f7: a save's cached reply holds no path; a replay rebuilds it from the
/// retry's arguments.
#[test]
fn a_cached_save_reply_keeps_no_path_and_a_replay_rebuilds_it() {
    let reply: CommandReply = Ok(CommandValue {
        workspace_file_written: Some(Box::new(
            goat2_contracts::workspace_files::WorkspaceFileWritten {
                relative_path: "notes/PATH-SENTINEL.md".into(),
                version: Some("sha256:x".into()),
            },
        )),
        ..Default::default()
    });
    let cached = without_saved_path(&reply);
    assert!(!format!("{cached:?}").contains("PATH-SENTINEL"));
    let retry: Command =
            serde_json::from_value(serde_json::json!({"type":"workspace_write_file",
            "reqId":"r","clientRequestId":"k","cwd":"/w","threadId":"t","relativePath":"notes/./PATH-SENTINEL.md",
            "contents":"x"}))
            .unwrap();
    let replayed = with_saved_path(cached, &retry).unwrap();
    assert_eq!(
        replayed.workspace_file_written.unwrap().relative_path,
        "notes/PATH-SENTINEL.md"
    );
}

/// Lane C review on 887b576: a file save's dedupe entry keeps a digest, never the contents.
#[test]
fn a_file_save_is_kept_only_as_a_keyed_digest() {
    let save = |contents: &str| -> Command {
        serde_json::from_value(
                serde_json::json!({"type":"workspace_write_file","reqId":"r",
                "clientRequestId":"k","cwd":"/w","threadId":"t","relativePath":"a.txt","contents":contents}),
            )
            .unwrap()
    };
    let kept = dedupe_args(&save("CONTENTS-SENTINEL-1"));
    assert!(kept.is_string(), "{kept}");
    assert!(!kept.to_string().contains("CONTENTS-SENTINEL-1"));
    assert_eq!(kept, dedupe_args(&save("CONTENTS-SENTINEL-1")));
    assert_ne!(kept, dedupe_args(&save("CONTENTS-SENTINEL-2")));
}

fn respond(secret: &str) -> Command {
    Command::ProviderAuthRespond {
        machine: None,
        req_id: "r".into(),
        client_request_id: "k".into(),
        instance_id: "codex".into(),
        flow_id: "flow-1".into(),
        interaction_id: "creds-1".into(),
        response: goat2_contracts::ProviderAuthResponse::Credentials {
            values: [("apiKey".to_owned(), secret.to_owned())].into(),
        },
    }
}

#[test]
fn a_sign_in_answer_is_kept_only_as_a_keyed_digest() {
    let kept = dedupe_args(&respond("sk-SECRET-1"));
    let Value::String(digest) = &kept else {
        panic!("not a digest: {kept}");
    };
    assert_eq!(digest.len(), 64);
    assert!(digest.chars().all(|c| c.is_ascii_hexdigit()));
    assert!(!kept.to_string().contains("sk-SECRET-1"));
    // A retry matches; another answer does not.
    assert_eq!(kept, dedupe_args(&respond("sk-SECRET-1")));
    assert_ne!(kept, dedupe_args(&respond("sk-SECRET-2")));
    // Not a bare hash of the arguments: the per-process key is mixed in.
    use sha2::Digest;
    let bare = sha2::Sha256::digest(serde_json::to_vec(&args_of(&respond("sk-SECRET-1"))).unwrap());
    let bare: String = bare.iter().map(|b| format!("{b:02x}")).collect();
    assert_ne!(digest, &bare);
}

#[test]
fn environment_values_are_kept_only_as_a_keyed_digest() {
    let frame = |value: Option<&str>| Command::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "k".into(),
        instance_id: "codex-2".into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled: true,
        display_name: None,
        config: Default::default(),
        environment: vec![goat2_contracts::ProviderEnvironmentPatch {
            name: "MY_TOKEN".into(),
            value: value.map(str::to_owned),
            sensitive: None,
        }],
        create_only: false,
        machine: None,
    };
    let kept = dedupe_args(&frame(Some("tok-SECRET-1")));
    assert!(kept.is_string(), "a digest: {kept}");
    assert!(!kept.to_string().contains("tok-SECRET-1"));
    assert_ne!(kept, dedupe_args(&frame(Some("tok-SECRET-2"))));
    // A removal carries no value: kept as is.
    assert!(dedupe_args(&frame(None)).is_object());
}

#[test]
fn antigravity_config_api_key_is_kept_only_as_a_keyed_digest() {
    let frame = |api_key: Option<&str>| Command::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "k".into(),
        instance_id: "antigravity".into(),
        driver: "antigravity".into(),
        acp_agent_id: None,
        enabled: true,
        display_name: None,
        config: goat2_contracts::ProviderConfigPatch(
            [(
                crate::providers::settings::API_KEY.to_owned(),
                api_key.map(str::to_owned),
            )]
            .into(),
        ),
        environment: Vec::new(),
        create_only: false,
        machine: None,
    };
    let kept = dedupe_args(&frame(Some("AIza-SECRET-1")));
    assert!(kept.is_string(), "expected keyed digest, got {kept}");
    assert!(!kept.to_string().contains("AIza-SECRET-1"));
    assert_ne!(kept, dedupe_args(&frame(Some("AIza-SECRET-2"))));
    // Clearing apiKey carries no secret value: kept as object.
    assert!(dedupe_args(&frame(None)).is_object());
}

#[test]
fn opencode_config_server_password_is_kept_only_as_a_keyed_digest() {
    let frame = |password: Option<&str>| Command::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "k".into(),
        instance_id: "opencode".into(),
        driver: "opencode".into(),
        acp_agent_id: None,
        enabled: true,
        display_name: None,
        config: goat2_contracts::ProviderConfigPatch(
            [
                (
                    crate::providers::settings::SERVER_URL.to_owned(),
                    Some("http://127.0.0.1:4096".to_owned()),
                ),
                (
                    crate::providers::settings::SERVER_PASSWORD.to_owned(),
                    password.map(str::to_owned),
                ),
            ]
            .into(),
        ),
        environment: Vec::new(),
        create_only: false,
        machine: None,
    };
    let kept = dedupe_args(&frame(Some("opencode-pw-SECRET-1")));
    assert!(kept.is_string(), "expected keyed digest, got {kept}");
    assert!(!kept.to_string().contains("opencode-pw-SECRET-1"));
    assert_ne!(kept, dedupe_args(&frame(Some("opencode-pw-SECRET-2"))));
    // Clearing serverPassword carries no secret value: kept as object.
    assert!(dedupe_args(&frame(None)).is_object());
}

#[test]
fn upsert_mcp_server_secrets_are_kept_only_as_a_keyed_digest() {
    let frame = |token: &str| Command::UpsertMcpServer {
        machine: None,
        req_id: "r".into(),
        client_request_id: "k".into(),
        name: "linear".into(),
        server: goat2_contracts::McpServerInput::Http {
            enabled: true,
            url: "https://mcp.linear.app/sse".into(),
            headers: std::collections::BTreeMap::from([(
                "Authorization".into(),
                goat2_contracts::McpSecretInput::Value {
                    value: token.into(),
                },
            )]),
        },
    };
    let kept = dedupe_args(&frame("Bearer MCP-SECRET-CANARY-1"));
    assert!(kept.is_string(), "expected keyed digest, got {kept}");
    assert!(!kept.to_string().contains("MCP-SECRET-CANARY-1"));
    assert_ne!(kept, dedupe_args(&frame("Bearer MCP-SECRET-CANARY-2")));
}

/// P3-T: the dedupe reruns only a refusal marked passing. The refusals given after work was
/// done (the terminal UI failing to open once the engine session stopped, a registry answer
/// that does not fit the wire, which can follow an install) are unmarked and replayed
/// although their reason is `not_available`; the TUI hold, the child budget and the registry
/// index refresh are marked and run again. The mark never changes the wire error.
#[test]
fn only_a_refusal_marked_passing_runs_again() {
    use crate::core::actor::{TUI_HOLDS, TUI_OPEN_FAILED};
    use crate::engine::acp::{REGISTRY_SHAPE_MISMATCH, RegistryRefusal};
    use goat2_engine_acp::registry::RegistryError;
    use goat2_engine_acp::registry::contracts::AcpRegistryOperationErrorReason as Why;

    let replayed: [Executed; 2] = [
        Err(Refusal::new(Reason::NotAvailable, TUI_OPEN_FAILED).into()),
        Err(registry_refusal(RegistryRefusal::ShapeMismatch)),
    ];
    for executed in &replayed {
        assert!(!passing_refusal(executed), "{executed:?}");
    }
    let Err(mismatch) = &replayed[1] else {
        unreachable!()
    };
    assert_eq!(
        mismatch.error,
        command_error(Reason::NotAvailable, REGISTRY_SHAPE_MISMATCH)
    );

    let rerun: [Executed; 3] = [
        Err(Refusal::passing(Reason::NotAllowed, TUI_HOLDS).into()),
        Err(Refused::passing(
            Reason::ChildBudget,
            crate::core::HostOptions::new(
                std::path::PathBuf::new(),
                1,
                String::new(),
                String::new(),
            )
            .child_budget_message(),
        )),
        Err(registry_refusal(RegistryRefusal::Failed(
            RegistryError::new(Why::RegistryUnavailable, "the index could not be fetched"),
        ))),
    ];
    for executed in &rerun {
        assert!(passing_refusal(executed), "{executed:?}");
    }
    let Err(hold) = &rerun[0] else { unreachable!() };
    assert_eq!(hold.error, command_error(Reason::NotAllowed, TUI_HOLDS));
}

#[test]
fn fork_reconciliation_is_not_a_passing_refusal() {
    let refusal = Refused::fork_reconcile(command_error(Reason::Internal, "append failed"));
    assert!(!passing_refusal(&Err(refusal.clone())));
    assert!(refusal.reconcile_fork);
    assert_eq!(refusal.error.reason, "unknown_outcome");
    assert!(refusal.error.retryable);
}

#[test]
fn dedupe_cache_evicts_lru_without_cliff_clear() {
    let mut cache = DedupeCache::with_capacity(4);
    let entry = |tag: &str| DedupeEntry {
        args: Some(serde_json::json!(tag)),
        rebuilt: None,
        reply: Ok(CommandValue::default()),
        rerun: false,
    };
    for key in ["k1", "k2", "k3", "k4"] {
        cache.insert(key.into(), entry(key));
    }
    assert_eq!(cache.len(), 4);
    // Touch k1 so k2 becomes the least recently used entry.
    assert!(cache.get("k1").is_some());
    cache.insert("k5".into(), entry("k5"));
    assert_eq!(cache.len(), 4);
    assert!(cache.contains_key("k1"), "recently accessed entry kept");
    assert!(!cache.contains_key("k2"), "oldest unused entry evicted");
    assert!(cache.contains_key("k3"));
    assert!(cache.contains_key("k4"));
    assert!(cache.contains_key("k5"));

    // Sustained overflow keeps the most recent 4 entries instead of clearing all.
    for i in 0..100 {
        let key = format!("seq-{i}");
        cache.insert(key.clone(), entry(&key));
    }
    assert_eq!(cache.len(), 4);
    for i in 96..100 {
        assert!(cache.contains_key(&format!("seq-{i}")));
    }
}

#[test]
fn rebuilt_dedupe_entry_matches_original_send_and_rejects_mismatched_args() {
    let thread_id = ThreadId::new("thr-1");
    let entry = DedupeEntry {
        args: None,
        rebuilt: Some(RebuiltInput {
            thread_id: thread_id.clone(),
            text: "hello".into(),
            attachments: Vec::new(),
            context_records: Vec::new(),
            first_input: true,
            project_id: None,
            model_override: None,
            quoted_message: None,
        }),
        reply: Ok(CommandValue {
            thread_id: Some(thread_id.clone()),
            input_id: Some(goat2_contracts::InputId::new("in-1")),
            ..Default::default()
        }),
        rerun: false,
    };
    let same_send = Command::SendInput {
        machine: None,
        req_id: "r1".into(),
        client_request_id: "c1".into(),
        thread_id: thread_id.clone(),
        text: "hello".into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        context_records: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    };
    let diff_text = Command::SendInput {
        machine: None,
        req_id: "r2".into(),
        client_request_id: "c1".into(),
        thread_id: thread_id.clone(),
        text: "other".into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        context_records: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    };
    let diff_cmd = Command::StopThread {
        machine: None,
        req_id: "r3".into(),
        client_request_id: "c1".into(),
        thread_id: thread_id.clone(),
        expected_run_id: None,
    };
    let dummy = serde_json::Value::Null;
    assert!(entry.matches(&same_send, &dummy));
    assert!(!entry.matches(&diff_text, &dummy));
    assert!(!entry.matches(&diff_cmd, &dummy));

    // Explicit args: None without rebuilt metadata stays preserved as wildcard.
    let wildcard = DedupeEntry {
        args: None,
        rebuilt: None,
        reply: Ok(CommandValue::default()),
        rerun: false,
    };
    assert!(wildcard.matches(&diff_cmd, &dummy));
}

#[tokio::test]
async fn change_thread_sanitizes_provider_options_before_switch_provider() {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use goat2_contracts::{
        ClientFrame, ProviderOptionSelection, ProviderOptionSelectionValue, ProviderProbeResult,
    };

    use crate::core::HostOptions;
    use crate::engine::EngineFactory;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    let codex_probe: ProviderProbeResult = serde_json::from_value(serde_json::json!({
        "installed": true,
        "version": "1.0",
        "status": "ready",
        "auth": { "status": "authenticated" },
        "models": [{
            "slug": "gpt-6.1-terra",
            "name": "GPT 6.1 Terra",
            "isCustom": false,
            "isDefault": true,
            "capabilities": {
                "optionDescriptors": [
                    {
                        "type": "select",
                        "id": "reasoningEffort",
                        "label": "Reasoning",
                        "role": "reasoning",
                        "options": [
                            {"id": "low", "label": "Low"},
                            {"id": "high", "label": "High"},
                            {"id": "xhigh", "label": "Extra High"}
                        ]
                    },
                    {
                        "type": "select",
                        "id": "serviceTier",
                        "label": "Tier",
                        "options": [
                            {"id": "standard", "label": "Standard"},
                            {"id": "priority", "label": "Priority"}
                        ]
                    }
                ]
            }
        }],
        "checkedAt": "2026-12-02T00:00:00Z"
    }))
    .unwrap();

    let target_probe: ProviderProbeResult = serde_json::from_value(serde_json::json!({
        "installed": true,
        "version": "1.0",
        "status": "ready",
        "auth": { "status": "authenticated" },
        "models": [
            {
                "slug": "model-effort",
                "name": "Model Effort",
                "isCustom": false,
                "isDefault": true,
                "capabilities": {
                    "optionDescriptors": [{
                        "type": "select",
                        "id": "effort",
                        "label": "Effort",
                        "role": "reasoning",
                        "options": [
                            {"id": "low", "label": "Low"},
                            {"id": "medium", "label": "Medium"},
                            {"id": "high", "label": "High"}
                        ]
                    }]
                }
            },
            {
                "slug": "model-plain",
                "name": "Model Plain",
                "isCustom": false,
                "isDefault": false,
                "capabilities": null
            }
        ],
        "checkedAt": "2026-12-02T00:00:00Z"
    }))
    .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let codex = FakeEngine::new(FakeScript::default());
    codex.set_probe(Ok(codex_probe));
    let other = FakeEngine::new(FakeScript::default());
    other.set_probe(Ok(target_probe));
    let factories: BTreeMap<String, Arc<dyn EngineFactory>> = [
        (
            "codex".to_owned(),
            Arc::new(codex) as Arc<dyn EngineFactory>,
        ),
        (
            "claudeAgent".to_owned(),
            Arc::new(other) as Arc<dyn EngineFactory>,
        ),
    ]
    .into_iter()
    .collect();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
    };
    let host = Host::open_with_factories(
        opts,
        Arc::new(store),
        factories,
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.command(ClientFrame::RefreshProviders {
        cwd: None,
        req_id: "r".into(),
        client_request_id: "rp-sanitize".into(),
        instance_id: None,
        refresh_models: None,
        machine: None,
    })
    .await
    .unwrap();

    let source_options = vec![
        ProviderOptionSelection {
            id: "reasoningEffort".into(),
            value: ProviderOptionSelectionValue::Text("high".into()),
        },
        ProviderOptionSelection {
            id: "serviceTier".into(),
            value: ProviderOptionSelectionValue::Text("priority".into()),
        },
    ];

    // 1. Started thread switching providers via Msg::SwitchProvider remaps compatible
    //    reasoning effort and drops source-only options.
    let started_id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "start-san-1".into(),
            kind: ThreadKind::User,
            title: Some("sanitize started".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-6.1-terra".into(),
                options: Some(source_options.clone()),
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("first turn".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        while host
            .store()
            .fold(&started_id)
            .is_none_or(|f| f.counters.runs == 0 || f.active_run_id.is_some())
        {
            // discipline-allow: test-fixed-sleep moved unchanged from core/commands.rs
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("initial turn completed");

    let other: Command = serde_json::from_value(serde_json::json!({
        "type":"start_thread", "reqId":"r", "clientRequestId":"switch-other-start",
        "kind":"user", "modelSelection":{"instanceId":"codex", "model":"gpt-6.1-terra"}
    }))
    .unwrap();
    let other_id = host.command(other).await.unwrap().thread_id.unwrap();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    MEMORY_TEST_PAUSE.lock().unwrap().insert(
        format!("switch-pause:{started_id}"),
        MergeTestPause {
            entered: entered_tx,
            release: release_rx,
        },
    );
    let switching_host = host.clone();
    let switching_id = started_id.clone();
    let switching_options = source_options.clone();
    let switching = tokio::spawn(async move {
        switching_host
            .command(ClientFrame::ChangeThread {
                machine: None,
                interaction_mode: None,
                req_id: "r".into(),
                client_request_id: "switch-to-effort".into(),
                thread_id: switching_id,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new("claudeAgent"),
                    model: "model-effort".into(),
                    options: Some(switching_options),
                }),
                runtime_mode: None,
                follow_up_mode: None,
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), entered_rx)
        .await
        .unwrap()
        .unwrap();
    let same: Command = serde_json::from_value(serde_json::json!({
        "type":"send_input", "reqId":"same", "clientRequestId":"switch-same-send",
        "threadId":started_id, "text":"same-thread queued", "mode":"followup"
    }))
    .unwrap();
    let other: Command = serde_json::from_value(serde_json::json!({
        "type":"send_input", "reqId":"other", "clientRequestId":"switch-other-send",
        "threadId":other_id, "text":"other-thread input", "mode":"followup"
    }))
    .unwrap();
    let same_host = host.clone();
    let mut same_task = tokio::spawn(async move { same_host.command(same).await });
    let same_result = tokio::time::timeout(Duration::from_millis(100), &mut same_task).await;
    let begin = std::time::Instant::now();
    let other_result = tokio::time::timeout(Duration::from_millis(500), host.command(other)).await;
    eprintln!("other thread send while switching: {:?}", begin.elapsed());
    let _ = release_tx.send(());
    assert!(
        same_result.is_err(),
        "same-thread input bypassed the actor switch"
    );
    assert!(other_result.is_ok(), "other-thread input blocked by switch");
    other_result.unwrap().unwrap();
    switching.await.unwrap().unwrap();
    same_task.await.unwrap().unwrap();

    let card = host.store().card(&started_id).unwrap();
    assert_eq!(card.engine.provider_instance_id.as_str(), "claudeAgent");
    assert_eq!(card.engine.model_selection.model, "model-effort");
    assert_eq!(
        card.engine.model_selection.options,
        Some(vec![ProviderOptionSelection {
            id: "effort".into(),
            value: ProviderOptionSelectionValue::Text("high".into()),
        }])
    );
    assert!(
        host.store()
            .read_after(&started_id, 0)
            .unwrap()
            .iter()
            .any(|l| matches!(
                &l.event,
                LogEvent::ProviderSwitched(s)
                    if s.provider_instance_id.as_str() == "claudeAgent"
                        && s.model_selection.options
                            == Some(vec![ProviderOptionSelection {
                                id: "effort".into(),
                                value: ProviderOptionSelectionValue::Text("high".into()),
                            }])
            )),
        "ProviderSwitched event must record sanitized options"
    );

    // 2. Switching to a target model with no optionDescriptors strips incompatible source
    //    options completely instead of leaking `reasoningEffort`.
    host.command(ClientFrame::ChangeThread {
        machine: None,
        interaction_mode: None,
        req_id: "r".into(),
        client_request_id: "switch-back-codex".into(),
        thread_id: started_id.clone(),
        model_selection: Some(ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: "gpt-6.1-terra".into(),
            options: None,
        }),
        runtime_mode: None,
        follow_up_mode: None,
    })
    .await
    .unwrap();
    host.command(ClientFrame::ChangeThread {
        machine: None,
        interaction_mode: None,
        req_id: "r".into(),
        client_request_id: "switch-to-plain".into(),
        thread_id: started_id.clone(),
        model_selection: Some(ModelSelection {
            instance_id: ProviderInstanceId::new("claudeAgent"),
            model: "model-plain".into(),
            options: Some(vec![ProviderOptionSelection {
                id: "reasoningEffort".into(),
                value: ProviderOptionSelectionValue::Text("xhigh".into()),
            }]),
        }),
        runtime_mode: None,
        follow_up_mode: None,
    })
    .await
    .unwrap();
    let card = host.store().card(&started_id).unwrap();
    assert_eq!(card.engine.provider_instance_id.as_str(), "claudeAgent");
    assert_eq!(card.engine.model_selection.model, "model-plain");
    assert_eq!(card.engine.model_selection.options, None);

    // 3. Unstarted thread cross-provider move also sanitizes incompatible options.
    let unstarted_id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: "start-san-unstarted".into(),
            kind: ThreadKind::User,
            title: Some("sanitize unstarted".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-6.1-terra".into(),
                options: Some(source_options.clone()),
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
        .unwrap();
    host.command(ClientFrame::ChangeThread {
        machine: None,
        interaction_mode: None,
        req_id: "r".into(),
        client_request_id: "move-unstarted-plain".into(),
        thread_id: unstarted_id.clone(),
        model_selection: Some(ModelSelection {
            instance_id: ProviderInstanceId::new("claudeAgent"),
            model: "model-plain".into(),
            options: Some(source_options),
        }),
        runtime_mode: None,
        follow_up_mode: None,
    })
    .await
    .unwrap();
    let unstarted_card = host.store().card(&unstarted_id).unwrap();
    assert_eq!(
        unstarted_card.engine.provider_instance_id.as_str(),
        "claudeAgent"
    );
    assert_eq!(unstarted_card.engine.model_selection.options, None);

    host.shutdown().await;
}

#[tokio::test]
async fn managed_secrets_commands_are_metadata_only_and_never_leak_canary() {
    use crate::api::WsHost;
    use goat2_contracts::{AgentSurfaceErrorCode, HostFrame, SecretPlaintext, SecretScope};

    const CANARY_A: &str = "canary-super-secret-value-9f8e7d6c";
    const CANARY_B: &str = "canary-rotated-secret-value-1a2b3c4d";

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open_unsynced(dir.path()).unwrap();
    let host = Host::open(
        crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        )),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();

    // 1. Initial list is empty.
    let listed_empty = host
        .command(Command::ListSecrets {
            machine: None,
            req_id: "r-list-0".into(),
            client_request_id: "cid-list-0".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        listed_empty.secrets.as_deref().map(Vec::as_slice),
        Some(&[][..])
    );

    // 2. Create secret returns metadata only; canary never appears in wire frame or dedupe cache.
    let created_val = host
        .command(Command::CreateSecret {
            machine: None,
            req_id: "r-create-1".into(),
            client_request_id: "cid-create-1".into(),
            name: "OPENAI_API_KEY".into(),
            scope: SecretScope::Provider,
            domain: Some("api.openai.com".into()),
            description: Some("Primary provider credential".into()),
            value: SecretPlaintext::new(CANARY_A),
        })
        .await
        .unwrap();
    let create_frame = HostFrame::command_ok("r-create-1", created_val.clone());
    let create_wire = serde_json::to_string(&create_frame).unwrap();
    assert!(!create_wire.contains(CANARY_A), "{create_wire}");
    let entry = created_val.secret.expect("secret metadata entry");
    assert_eq!(entry.name, "OPENAI_API_KEY");
    assert_eq!(entry.scope, SecretScope::Provider);
    assert_eq!(entry.domain.as_deref(), Some("api.openai.com"));
    assert!(entry.rotated_at.is_none());
    assert!(
        !host
            .inner
            .dedupe
            .lock()
            .unwrap()
            .entries
            .contains_key("cid-create-1"),
        "create_secret must bypass DedupeCache"
    );

    // 3. Duplicate create fails with already_exists and never echoes canary.
    let dup_err = host
        .command(Command::CreateSecret {
            machine: None,
            req_id: "r-create-dup".into(),
            client_request_id: "cid-create-dup".into(),
            name: "openai_api_key".into(),
            scope: SecretScope::Global,
            domain: None,
            description: None,
            value: SecretPlaintext::new(CANARY_B),
        })
        .await
        .unwrap_err();
    assert_eq!(dup_err.code, AgentSurfaceErrorCode::Conflict);
    assert_eq!(dup_err.reason, "already_exists");
    let dup_wire = serde_json::to_string(&HostFrame::command_err("r-create-dup", dup_err)).unwrap();
    assert!(!dup_wire.contains(CANARY_A));
    assert!(!dup_wire.contains(CANARY_B));

    // 4. List returns metadata only; zero canary leakage.
    let listed = host
        .command(Command::ListSecrets {
            machine: None,
            req_id: "r-list-1".into(),
            client_request_id: "cid-list-1".into(),
        })
        .await
        .unwrap();
    let list_wire =
        serde_json::to_string(&HostFrame::command_ok("r-list-1", listed.clone())).unwrap();
    assert!(!list_wire.contains(CANARY_A));
    assert_eq!(listed.secrets.as_deref().map(Vec::len), Some(1));

    // 5. Rotate updates rotatedAt and returns metadata only; zero canary leakage.
    let rotated = host
        .command(Command::RotateSecret {
            machine: None,
            req_id: "r-rot-1".into(),
            client_request_id: "cid-rot-1".into(),
            id: entry.id.clone(),
            value: SecretPlaintext::new(CANARY_B),
        })
        .await
        .unwrap();
    let rot_wire =
        serde_json::to_string(&HostFrame::command_ok("r-rot-1", rotated.clone())).unwrap();
    assert!(!rot_wire.contains(CANARY_A));
    assert!(!rot_wire.contains(CANARY_B));
    assert!(rotated.secret.as_ref().unwrap().rotated_at.is_some());

    // 6. Error paths (invalid name, missing rotate id) never leak canary.
    let bad_name_err = host
        .command(Command::CreateSecret {
            machine: None,
            req_id: "r-bad-name".into(),
            client_request_id: "cid-bad-name".into(),
            name: "../bad/name".into(),
            scope: SecretScope::Global,
            domain: None,
            description: None,
            value: SecretPlaintext::new(CANARY_A),
        })
        .await
        .unwrap_err();
    assert_eq!(bad_name_err.code, AgentSurfaceErrorCode::InvalidRequest);
    assert_eq!(bad_name_err.reason, "invalid_name");
    assert!(!format!("{bad_name_err:?}").contains(CANARY_A));

    let missing_err = host
        .command(Command::RotateSecret {
            machine: None,
            req_id: "r-missing".into(),
            client_request_id: "cid-missing".into(),
            id: "sec_00000000000000000000000000000000".into(),
            value: SecretPlaintext::new(CANARY_B),
        })
        .await
        .unwrap_err();
    assert_eq!(missing_err.code, AgentSurfaceErrorCode::NotFound);
    assert_eq!(missing_err.reason, "secret_not_found");
    assert!(!format!("{missing_err:?}").contains(CANARY_B));

    // 7. Revoke deletes secret and removes it from subsequent list.
    let revoked = host
        .command(Command::RevokeSecret {
            machine: None,
            req_id: "r-rev-1".into(),
            client_request_id: "cid-rev-1".into(),
            id: entry.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        revoked.revoked_secret_id.as_deref().map(String::as_str),
        Some(entry.id.as_str())
    );

    let listed_after = host
        .command(Command::ListSecrets {
            machine: None,
            req_id: "r-list-2".into(),
            client_request_id: "cid-list-2".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        listed_after.secrets.as_deref().map(Vec::as_slice),
        Some(&[][..])
    );

    // Confirm on-disk metadata file never contains any canary.
    let index_text =
        std::fs::read_to_string(dir.path().join("secrets/managed-secrets.json")).unwrap();
    assert!(!index_text.contains(CANARY_A));
    assert!(!index_text.contains(CANARY_B));
}

#[tokio::test]
async fn df411_update_settings_persists_and_broadcasts_cua_strict_input_guards() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open_unsynced(dir.path()).unwrap();
    let host = Host::open(
        crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        )),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let watch_rx = host.watch_settings();
    // Opt-in (owner 2026-12-19): strict input guards are off on a fresh host.
    assert!(!host.inner.settings.get().cua_strict_input_guards);
    assert!(!watch_rx.borrow().cua_strict_input_guards);
    let enable: Command = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "r-df411-on",
        "clientRequestId": "cid-df411-on",
        "cuaStrictInputGuards": true
    }))
    .expect("deserialize UpdateSettings with cuaStrictInputGuards: true");
    host.command(enable).await.expect("enable strict guards");
    assert!(host.inner.settings.get().cua_strict_input_guards);
    assert!(watch_rx.borrow().cua_strict_input_guards);
    let disable: Command = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "r-df411-off",
        "clientRequestId": "cid-df411-off",
        "cuaStrictInputGuards": false
    }))
    .expect("deserialize UpdateSettings with cuaStrictInputGuards: false");
    host.command(disable).await.expect("disable strict guards");
    assert!(!host.inner.settings.get().cua_strict_input_guards);
    assert!(!watch_rx.borrow().cua_strict_input_guards);
}

#[tokio::test]
async fn update_settings_persists_and_broadcasts_final_confirm_default_false() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open_unsynced(dir.path()).unwrap();
    let host = Host::open(
        crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        )),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let watch_rx = host.watch_settings();
    assert!(!host.inner.settings.get().final_confirm);
    assert!(!watch_rx.borrow().final_confirm);

    let enable: Command = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "r-fc-on",
        "clientRequestId": "cid-fc-on",
        "finalConfirm": true
    }))
    .expect("deserialize UpdateSettings with finalConfirm: true");
    host.command(enable).await.expect("enable final confirm");
    assert!(host.inner.settings.get().final_confirm);
    assert!(watch_rx.borrow().final_confirm);

    let disable: Command = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "r-fc-off",
        "clientRequestId": "cid-fc-off",
        "finalConfirm": false
    }))
    .expect("deserialize UpdateSettings with finalConfirm: false");
    host.command(disable).await.expect("disable final confirm");
    assert!(!host.inner.settings.get().final_confirm);
    assert!(!watch_rx.borrow().final_confirm);
}

#[tokio::test]
async fn notification_scope_patch_persists_and_gets() {
    use crate::push::doorbell::{HostOutputGate, OutputGate};
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open_unsynced(dir.path()).unwrap();
    let host = Host::open(
        crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let mut notifications = serde_json::to_value(host.inner.settings.get().notifications).unwrap();
    notifications["agentScope"] = serde_json::json!("owned_agents_only");
    let patch: Command = serde_json::from_value(serde_json::json!({
        "type": "update_settings", "reqId": "scope", "clientRequestId": "scope", "notifications": notifications
    })).unwrap();
    host.command(patch).await.unwrap();
    assert_eq!(
        host.inner.settings.get().notifications.agent_scope(),
        goat2_contracts::AgentNotificationScope::OwnedAgentsOnly
    );
    let disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("settings.json")).unwrap()).unwrap();
    assert_eq!(
        disk["settings"]["notifications"]["agentScope"],
        "owned_agents_only"
    );
    let reloaded: goat2_contracts::HostSettingsFile = serde_json::from_value(disk).unwrap();
    assert_eq!(
        reloaded.settings.notifications.agent_scope(),
        goat2_contracts::AgentNotificationScope::OwnedAgentsOnly
    );
    let gate = HostOutputGate(Arc::downgrade(&host.inner));
    assert!(
        !gate
            .allowed(&goat2_contracts::ThreadId::new("missing"))
            .await
    );
    assert_eq!(
        gate.badge_hint(crate::push::sign::PushKind::NeedsYou),
        Some(0)
    );
}

/// B-18: under "Only my agents" the doorbell admits the owner's own thread and refuses a thread of an
/// organization bot, which "All agents" lets through to the usual output checks.
#[tokio::test]
async fn owned_agents_only_refuses_a_foreign_bot_thread_at_admission() {
    use crate::push::doorbell::{HostOutputGate, OutputGate};
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open_unsynced(dir.path()).unwrap();
    let host = Host::open(
        crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let face = goat2_contracts::BotFace {
        shape: "circle".into(),
        color: "blue".into(),
        goat: false,
        image_url: None,
        image_crop: None,
    };
    let org = crate::bot::registry::create_bot(
        &host,
        "org".into(),
        "test".into(),
        face,
        crate::core::test_hosts::selection(),
        goat2_contracts::BotRole::Member,
    )
    .unwrap()
    .bot_id;
    crate::bot::registry::update_bot(&host, &org, |b| {
        b.trust_origin = goat2_contracts::bot::BotTrustOrigin::Organization;
    })
    .unwrap();
    let thread = |kind, bot_id| {
        crate::core::commands::create_thread(
            &host,
            None,
            crate::core::commands::NewThread {
                project_id: None,
                kind,
                side_chat_of: None,
                title: "t".into(),
                bot_id,
                parent: None,
                launched_by: None,
                bot_work_kind: None,
                engine: goat2_contracts::EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: crate::core::test_hosts::selection(),
                    runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                    cwd: "/tmp".into(),
                },
            },
        )
        .unwrap()
        .id
    };
    let mine = thread(goat2_contracts::ThreadKind::User, None);
    let foreign = thread(goat2_contracts::ThreadKind::Bot, Some(org));
    let gate = HostOutputGate(Arc::downgrade(&host.inner));
    let all_agents_foreign = gate.allowed(&foreign).await;
    host.inner
        .settings
        .update(|s| {
            s.notifications.agent_scope =
                Some(goat2_contracts::AgentNotificationScope::OwnedAgentsOnly);
        })
        .unwrap();
    assert!(
        gate.allowed(&mine).await,
        "the owner's own thread still alerts"
    );
    assert!(
        !gate.allowed(&foreign).await,
        "an organization bot's thread is refused"
    );
    assert!(
        all_agents_foreign,
        "All agents leaves the foreign bot to the usual checks"
    );
}

/// Part 6A-4: the person's agent browser access switch persists, broadcasts, and reaches the
/// screen supervisor's live browser policy without a restart.
#[tokio::test]
async fn p6a4_update_settings_persists_agent_browser_access_and_policy_follows() {
    use crate::screen::browser_policy::{BrowserPolicySource, SettingsBrowserPolicy};
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open_unsynced(dir.path()).unwrap();
    let host = Host::open(
        crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        )),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let watch_rx = host.watch_settings();
    let policy = SettingsBrowserPolicy::new(watch_rx.clone());
    assert!(host.inner.settings.get().enable_agent_browser_access);
    assert!(policy.browser_policy().allows_agents());

    let off: Command = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "r-p6a4-off",
        "clientRequestId": "cid-p6a4-off",
        "enableAgentBrowserAccess": false
    }))
    .expect("deserialize UpdateSettings with enableAgentBrowserAccess: false");
    host.command(off)
        .await
        .expect("turn agent browser access off");
    assert!(!host.inner.settings.get().enable_agent_browser_access);
    assert!(!watch_rx.borrow().enable_agent_browser_access);
    assert!(!policy.browser_policy().allows_agents());
    let on_disk = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
    assert!(
        on_disk.contains("\"enableAgentBrowserAccess\": false"),
        "{on_disk}"
    );
}

// P5-09 review R2: a clean_worktree_build_artifacts whose caller goes away mid-run leaves the
// removal running under its lease and caches a non-retryable unknown outcome, so a same-key retry
// after the removal ended never removes again (a rebuilt target/ stays).
#[tokio::test]
async fn cancelled_build_output_clean_answers_unknown_and_never_reruns() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    let git = |cwd: &std::path::Path, args: &[&str]| {
        let out = goat2_host_testkit::git()
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
    };
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let root = dir.path().join("project");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("README.md"), "x").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "init"]);
    let root = root.canonicalize().unwrap();
    std::fs::write(root.join(".git/info/exclude"), "target/\n").unwrap();
    std::fs::write(
        data.join("projects.json"),
        serde_json::json!({"version": 1, "projects": [{
            "id": "p-cancel", "title": "p", "workspaceRoot": root.to_string_lossy(),
            "defaultModelSelection": null, "scripts": [],
            "createdAt": "2026-11-30T00:00:00.000Z", "updatedAt": "2026-11-30T00:00:00.000Z",
            "archivedAt": null, "deletedAt": null
        }]})
        .to_string(),
    )
    .unwrap();
    let wt = data.join("worktrees/project/cancel");
    std::fs::create_dir_all(wt.parent().unwrap()).unwrap();
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "cancel",
            &wt.to_string_lossy(),
        ],
    );
    let wt = wt.canonicalize().unwrap();
    for i in 0..2000 {
        let deps = wt.join(format!("target/debug/deps/d{}", i % 50));
        std::fs::create_dir_all(&deps).unwrap();
        std::fs::write(deps.join(format!("f{i}")), "x").unwrap();
    }
    let (store, _) = LaneAStore::open(&data).unwrap();
    let host = Host::open(
        HostOptions::new(data.clone(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let frame = || -> Command {
        serde_json::from_value(serde_json::json!({
            "type": "clean_worktree_build_artifacts", "reqId": "r",
            "clientRequestId": "clean-cancel", "path": wt.to_string_lossy()
        }))
        .unwrap()
    };
    let first = tokio::spawn({
        let host = host.clone();
        let frame = frame();
        async move { host.command(frame).await }
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !host
        .inner
        .in_flight
        .lock()
        .unwrap()
        .contains_key("clean-cancel")
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the clean never started"
        );
        tokio::task::yield_now().await;
    }
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    // Whatever the removal did, it ends under its lease; then a build makes target/ again.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while crate::worktree::lease::try_share(&wt).is_err() {
        assert!(
            std::time::Instant::now() < deadline,
            "the removal never ended"
        );
        // discipline-allow: test-fixed-sleep a bounded 10 s poll interval for the lease release, never a fixed wait
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    std::fs::create_dir_all(wt.join("target/rebuilt")).unwrap();
    let retry = host.command(frame()).await.unwrap_err();
    assert_eq!(retry.reason, "unknown_outcome", "{retry:?}");
    assert!(!retry.retryable);
    assert!(
        retry.message.contains("Build output may have been removed"),
        "{retry:?}"
    );
    assert!(
        wt.join("target/rebuilt").exists(),
        "a retry never removes again"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn bot_channel_rejects_when_disabled_and_bypasses_dedupe_cache() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::{
        AgentSurfaceErrorCode, BotChannelOp, ChannelPlatform, ClientFrame, SecretPlaintext,
    };

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    // Enabled by default; negative gate test explicitly turns it off.
    assert!(opts.bot_channels_enabled);
    opts.bot_channels_enabled = false;
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    // Explicit disabled gate check
    assert!(!host.bot_channels_enabled());
    assert!(!host.serves_bot_channels());
    assert!(!host.serves_sidecars());

    let frame = ClientFrame::BotChannel {
        req_id: "r-bot-1".into(),
        client_request_id: "cid-bot-secret-1".into(),
        request: BotChannelOp::ConfigureByob {
            platform: ChannelPlatform::Discord,
            connection_id: Some("disc-1".into()),
            enabled: true,
            auth_mode: None,
            unlinked_runtime_mode_ceiling: None,
            channel_scope: None,
            allowed_scope_ids: None,
            bot_bindings: None,
            credentials: Some(goat2_contracts::ChannelCredentialsInput {
                bot_token: Some(SecretPlaintext::new("DISCORD_CANARY_TOKEN_XYZ")),
                ..Default::default()
            }),
        },
        machine: None,
    };
    assert_eq!(dedupe_args(&frame), serde_json::Value::Null);

    let err = host.command(frame.clone()).await.unwrap_err();
    assert_eq!(err.code, AgentSurfaceErrorCode::Unavailable);
    assert_eq!(err.reason, "bot_channels_disabled");
    assert!(!err.retryable);
    assert!(!err.message.contains("DISCORD_CANARY_TOKEN_XYZ"));
    assert!(
        !host
            .inner
            .dedupe
            .lock()
            .unwrap()
            .entries
            .contains_key("cid-bot-secret-1"),
        "bot_channel must bypass DedupeCache"
    );

    // Repeating with the same clientRequestId must not replay from dedupe; it re-runs the gate.
    let err2 = host.command(frame).await.unwrap_err();
    assert_eq!(err2.reason, "bot_channels_disabled");

    host.shutdown().await;
}

#[tokio::test]
async fn additional_workspace_roots_persist_on_one_chat_and_invalid_folders_are_refused() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    let tmp = tempfile::tempdir().unwrap();
    let primary = tmp.path().join("client");
    let secondary = tmp.path().join("server");
    let data = tmp.path().join("host");
    for path in [&primary, &secondary, &data] {
        std::fs::create_dir(path).unwrap();
    }
    let open = || {
        let (store, _) = LaneAStore::open(&data).unwrap();
        Host::open(
            HostOptions::new(
                data.clone(),
                1,
                "token".into(),
                primary.display().to_string(),
            ),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(&data).unwrap(),
        )
        .unwrap()
    };
    let start = |key: &str, paths: Vec<&std::path::Path>| {
        serde_json::from_value(serde_json::json!({
            "type": "start_thread", "reqId": key, "clientRequestId": key, "kind": "user",
            "cwd": primary, "modelSelection": { "instanceId": "codex", "model": "test-model" },
            "additionalWorkspaceRoots": paths
        }))
        .unwrap()
    };
    let host = open();
    host.start(&[]).await.unwrap();
    assert!(
        host.command(start("bad", vec![&secondary, &tmp.path().join("missing")]))
            .await
            .is_err()
    );
    let id = host
        .command(start("valid", vec![&secondary, &primary, &secondary]))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    host.shutdown().await;
    drop(host);
    let host = open();
    let card = host.inner.store.card(&id).unwrap();
    let canonical = secondary.canonicalize().unwrap();
    let expected = goat2_engine_api::verbatim::plain_path(&canonical)
        .to_string_lossy()
        .into_owned();
    assert_eq!(card.engine.additional_workspace_roots, Some(vec![expected]));
    assert_eq!(std::path::Path::new(&card.engine.cwd), primary);
    // Side chat started without explicit modelSelection must not inherit additional_workspace_roots.
    let side_id = host
        .command(
            serde_json::from_value(serde_json::json!({
                "type": "start_thread", "reqId": "side-1", "clientRequestId": "side-1",
                "kind": "user", "sideChatOf": id
            }))
            .unwrap(),
        )
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let side_card = host.inner.store.card(&side_id).unwrap();
    assert_eq!(side_card.engine.additional_workspace_roots, None);
    host.shutdown().await;
}

#[tokio::test]
async fn rebuild_dedupe_uses_bounded_tail_read_not_full_log_scan() {
    use crate::store::{LaneAStore, ThreadStore};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct DedupeReadCountingStore {
        inner: Arc<LaneAStore>,
        read_after_calls: AtomicUsize,
        page_cursor_calls: AtomicUsize,
    }
    impl ThreadStore for DedupeReadCountingStore {
        fn index_epoch(&self) -> goat2_contracts::Epoch {
            self.inner.index_epoch()
        }
        fn create(
            &self,
            id: &ThreadId,
            created: goat2_contracts::ThreadCreated,
        ) -> crate::store::StoreResult<crate::store::Appended> {
            self.inner.create(id, created)
        }
        fn append(
            &self,
            id: &ThreadId,
            events: Vec<LogEvent>,
        ) -> crate::store::StoreResult<crate::store::Appended> {
            self.inner.append(id, events)
        }
        fn card(&self, id: &ThreadId) -> Option<goat2_contracts::ThreadCard> {
            self.inner.card(id)
        }
        fn fold(&self, id: &ThreadId) -> Option<goat2_contracts::Fold> {
            self.inner.fold(id)
        }
        fn card_and_fold(
            &self,
            id: &ThreadId,
        ) -> Option<(goat2_contracts::ThreadCard, goat2_contracts::Fold)> {
            self.inner.card_and_fold(id)
        }
        fn cards(&self) -> Vec<goat2_contracts::ThreadCard> {
            self.inner.cards()
        }
        fn cards_after(
            &self,
            after: Option<&goat2_contracts::CardCursor>,
        ) -> crate::store::CardsAfter {
            self.inner.cards_after(after)
        }
        fn subscribe_cards(
            &self,
            after: Option<&goat2_contracts::CardCursor>,
        ) -> (
            crate::store::CardsAfter,
            std::sync::mpsc::Receiver<crate::store::StoreCardUpdate>,
        ) {
            self.inner.subscribe_cards(after)
        }
        fn delete(&self, id: &ThreadId) -> crate::store::StoreResult<()> {
            self.inner.delete(id)
        }
        fn thread_epoch(&self, id: &ThreadId) -> Option<goat2_contracts::Epoch> {
            self.inner.thread_epoch(id)
        }
        fn last_seq(&self, id: &ThreadId) -> Option<u64> {
            self.inner.last_seq(id)
        }
        fn read_after(
            &self,
            id: &ThreadId,
            after: u64,
        ) -> crate::store::StoreResult<Vec<goat2_contracts::LogLine>> {
            self.read_after_calls.fetch_add(1, Ordering::SeqCst);
            self.inner.read_after(id, after)
        }
        fn read_page(
            &self,
            id: &ThreadId,
            before: u64,
            limit: usize,
        ) -> crate::store::StoreResult<(Vec<goat2_contracts::LogLine>, bool)> {
            self.inner.read_page(id, before, limit)
        }
        fn read_page_cursor(
            &self,
            id: &ThreadId,
            before: u64,
            limit: usize,
        ) -> crate::store::StoreResult<(Vec<goat2_contracts::LogLine>, bool, Option<u64>)> {
            self.page_cursor_calls.fetch_add(1, Ordering::SeqCst);
            self.inner.read_page_cursor(id, before, limit)
        }
        fn read_page_sized(
            &self,
            id: &ThreadId,
            before: u64,
            limit: usize,
        ) -> crate::store::StoreResult<(Vec<(goat2_contracts::LogLine, usize)>, bool, Option<u64>)>
        {
            self.inner.read_page_sized(id, before, limit)
        }
        fn read_blob(
            &self,
            id: &ThreadId,
            blob: &goat2_contracts::BlobRef,
        ) -> crate::store::StoreResult<Vec<u8>> {
            self.inner.read_blob(id, blob)
        }
        fn latest_checkpoint_seq(&self, id: &ThreadId) -> crate::store::StoreResult<Option<u64>> {
            self.inner.latest_checkpoint_seq(id)
        }
        fn latest_run_started(
            &self,
            id: &ThreadId,
        ) -> crate::store::StoreResult<Option<goat2_contracts::RunId>> {
            self.inner.latest_run_started(id)
        }
        fn flush(&self) -> crate::store::StoreResult<()> {
            self.inner.flush()
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (raw_store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
    let counting = Arc::new(DedupeReadCountingStore {
        inner: Arc::new(raw_store),
        read_after_calls: AtomicUsize::new(0),
        page_cursor_calls: AtomicUsize::new(0),
    });
    let host = Host::open(
        crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
        counting.clone(),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();

    let make_created = |title: &str, project_id: &str| -> goat2_contracts::ThreadCreated {
        serde_json::from_value(serde_json::json!({
            "kind": "user",
            "title": title,
            "projectId": project_id,
            "engine": {
                "providerInstanceId": "codex",
                "modelSelection": {"instanceId": "codex", "model": "test-model"},
                "runtimeMode": "full-access",
                "cwd": "/tmp"
            },
            "followUpMode": "steer"
        }))
        .unwrap()
    };
    let make_input = |input_id: &str, crid: &str, text: &str| -> LogEvent {
        serde_json::from_value(serde_json::json!({
            "type": "input.accepted",
            "inputId": input_id,
            "from": {"kind": "user"},
            "mode": "followup",
            "text": text,
            "attachments": [],
            "clientRequestId": crid,
            "startsRun": false
        }))
        .unwrap()
    };

    // Long thread (> 600 lines): early input + 600 filler events + tail input.
    let long_id = ThreadId::new("thr_long_dedupe");
    counting
        .create(&long_id, make_created("Long", "proj-long"))
        .unwrap();
    let mut long_events = vec![make_input("in-old", "cr-old", "ancient message")];
    for i in 0..600 {
        long_events.push(LogEvent::ThreadChanged(Box::new(
            goat2_contracts::ThreadChanged {
                title: Some(format!("Long {i}")),
                ..Default::default()
            },
        )));
    }
    long_events.push(make_input("in-tail", "cr-tail", "recent message"));
    counting.append(&long_id, long_events).unwrap();

    // Short thread (<= 256 lines): first input must keep first_input == true.
    let short_id = ThreadId::new("thr_short_dedupe");
    counting
        .create(&short_id, make_created("Short", "proj-short"))
        .unwrap();
    counting
        .append(
            &short_id,
            vec![make_input("in-short", "cr-short", "first message")],
        )
        .unwrap();

    super::rebuild_dedupe(&host).await;

    assert_eq!(
        counting.read_after_calls.load(Ordering::SeqCst),
        0,
        "rebuild_dedupe must use bounded tail pages instead of full read_after(0)"
    );
    assert!(
        counting.page_cursor_calls.load(Ordering::SeqCst) >= 2,
        "rebuild_dedupe must read bounded pages via read_page_cursor"
    );

    let mut dedupe = host.inner.dedupe.lock().unwrap();
    let tail_entry = dedupe.get("cr-tail").expect("tail input rebuilt").clone();
    let tail_rebuilt = tail_entry.rebuilt.expect("rebuilt tail");
    assert_eq!(tail_rebuilt.text, "recent message");
    assert!(
        !tail_rebuilt.first_input,
        "truncated long thread must not mark tail as first_input"
    );
    assert_eq!(
        tail_rebuilt.project_id,
        Some(goat2_contracts::ProjectId::new("proj-long"))
    );

    let short_entry = dedupe.get("cr-short").expect("short input rebuilt").clone();
    let short_rebuilt = short_entry.rebuilt.expect("rebuilt short");
    assert_eq!(short_rebuilt.text, "first message");
    assert!(
        short_rebuilt.first_input,
        "short thread must preserve first_input == true"
    );
    assert_eq!(
        short_rebuilt.project_id,
        Some(goat2_contracts::ProjectId::new("proj-short"))
    );
}

/// Additional workspace folders start with the drivers that take them, and are refused for the rest
/// at the start and when a chat that has them moves to another provider.
#[tokio::test]
async fn additional_workspace_roots_need_a_driver_that_takes_them() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::EngineFactory;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;

    let tmp = tempfile::tempdir().unwrap();
    let [primary, secondary, data] = ["client", "server", "host"].map(|name| {
        let path = tmp.path().join(name);
        std::fs::create_dir(&path).unwrap();
        path
    });
    let factories = ["codex", "claudeAgent", "antigravity", "muse", "grok"]
        .map(|driver| {
            let engine: Arc<dyn EngineFactory> = Arc::new(FakeEngine::new(FakeScript::default()));
            (driver.to_owned(), engine)
        })
        .into();
    let (store, _) = LaneAStore::open(&data).unwrap();
    let host = Host::open_with_factories(
        HostOptions::new(
            data.clone(),
            1,
            "token".into(),
            primary.display().to_string(),
        ),
        Arc::new(store),
        factories,
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let start = |driver: &str| {
        serde_json::from_value(serde_json::json!({
            "type": "start_thread", "reqId": driver, "clientRequestId": driver, "kind": "user",
            "cwd": primary, "modelSelection": { "instanceId": driver, "model": "test-model" },
            "additionalWorkspaceRoots": [secondary]
        }))
        .unwrap()
    };
    let mut started = None;
    for driver in ["codex", "claudeAgent", "antigravity", "muse"] {
        let id = host
            .command(start(driver))
            .await
            .unwrap_or_else(|error| panic!("{driver}: {error:?}"))
            .thread_id
            .unwrap();
        let card = host.inner.store.card(&id).unwrap();
        assert_eq!(
            card.engine
                .additional_workspace_roots
                .map(|roots| roots.len()),
            Some(1),
            "{driver}"
        );
        started = Some(id);
    }
    let refused = host.command(start("grok")).await.unwrap_err();
    assert_eq!(refused.message, ADDITIONAL_FOLDERS_UNSUPPORTED);

    let id = started.unwrap();
    let selection = |driver: &str| goat2_contracts::ModelSelection {
        instance_id: goat2_contracts::ProviderInstanceId::new(driver),
        model: "test-model".into(),
        options: None,
    };
    let moved = provider_change(&host, &id, &selection("codex")).unwrap();
    assert_eq!(moved.as_ref().map(|i| i.as_str()), Some("codex"));
    let refused = provider_change(&host, &id, &selection("grok")).unwrap_err();
    assert_eq!(refused.message, ADDITIONAL_FOLDERS_UNSUPPORTED);
    host.shutdown().await;
}

#[test]
fn acp_agents_take_additional_folders_only_where_they_can_say_so() {
    for driver in [
        "codex",
        "claudeAgent",
        "antigravity",
        "acpRegistry",
        "muse",
        "opencode",
    ] {
        assert!(takes_additional_workspace_roots(driver), "{driver}");
    }
    for driver in ["grok", "fx", "cursor", "pi", "omo", ""] {
        assert!(!takes_additional_workspace_roots(driver), "{driver}");
    }
}
