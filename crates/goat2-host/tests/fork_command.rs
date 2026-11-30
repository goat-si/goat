use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, EngineDriver, EngineRef, EngineTurnRef, FollowUpMode, LogEvent, NativeRefStrength,
    ProviderCapabilities, RunAccepted, RunFinished, RunId, RunOutcome, RunStarted, ThreadCard,
    ThreadCreated, ThreadId, ThreadKind,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::EngineError;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};

struct Harness {
    _dir: tempfile::TempDir,
    host: Host,
    fake: FakeEngine,
    source: ThreadId,
}

async fn harness() -> Harness {
    harness_with_git(false).await
}

async fn harness_with_git(with_git: bool) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    if with_git {
        std::fs::create_dir(&repo).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "test@example.com"],
            &["config", "user.name", "Test"],
        ] {
            assert!(
                std::process::Command::new("git")
                    .current_dir(&repo)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        std::fs::write(repo.join("tracked"), "base\n").unwrap();
        for args in [&["add", "."][..], &["commit", "-q", "-m", "initial"]] {
            assert!(
                std::process::Command::new("git")
                    .current_dir(&repo)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
    }
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let fake = FakeEngine::new(FakeScript::default());
    let mut caps: ProviderCapabilities = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/provider_capabilities/example.json"
    ))
    .unwrap();
    caps.identity.native_thread_ids = NativeRefStrength::Strong;
    caps.identity.native_turn_ids = NativeRefStrength::Strong;
    caps.threads.can_fork_thread = true;
    caps.threads.can_fork_from_turn = true;
    caps.context.accepts_synthetic_user_context = true;
    caps.context.can_consume_handoff_summaries = true;
    caps.context.supports_full_thread_handoff = true;
    fake.set_fork_capabilities(caps);
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    if with_git {
        card.engine.cwd = repo.to_string_lossy().into_owned();
    }
    let source = ThreadId::new("fork-source");
    store
        .create(
            &source,
            ThreadCreated {
                kind: ThreadKind::User,
                title: "source".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Steer,
            },
        )
        .unwrap();
    let source_ref = EngineRef {
        driver: EngineDriver::Codex,
        id: "native-source".into(),
    };
    store
        .append(
            &source,
            vec![
                LogEvent::RunStarted(RunStarted {
                    run_id: RunId::new("run"),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: Some(source_ref),
                }),
                LogEvent::RunAccepted(RunAccepted {
                    run_id: RunId::new("run"),
                    engine_turn_ref: EngineTurnRef {
                        driver: EngineDriver::Codex,
                        id: "turn".into(),
                    },
                }),
                LogEvent::ItemCompleted(Box::new(goat2_contracts::ItemCompleted {
                    run_id: RunId::new("run"),
                    item: goat2_contracts::TurnItem {
                        id: goat2_contracts::ItemId::new("source-item"),
                        thread_id: source.clone(),
                        run_id: Some(RunId::new("run")),
                        provider_thread_id: None,
                        provider_turn_id: None,
                        native_item_ref: None,
                        parent_item_id: None,
                        ordinal: 0,
                        status: goat2_contracts::TurnItemStatus::Completed,
                        title: None,
                        started_at: None,
                        completed_at: None,
                        updated_at: "2026-01-01T00:00:00Z".into(),
                        body: goat2_contracts::TurnItemBody::UserMessage {
                            created_by: goat2_contracts::Actor::User,
                            creation_source: goat2_contracts::CreationSource::Web,
                            message_id: goat2_contracts::MessageId::new("source-message"),
                            sender_thread_id: None,
                            input_intent: goat2_contracts::UserMessageInputIntent::TurnStart,
                            text: "distinct source history".into(),
                            attachments: vec![],
                        },
                    },
                    engine_locator: None,
                    blob: None,
                })),
                LogEvent::RunFinished(RunFinished {
                    run_id: RunId::new("run"),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                }),
            ],
        )
        .unwrap();
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        ..HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into())
    };
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open(opts, store, Arc::new(fake.clone()), stall).unwrap();
    host.start(&[]).await.unwrap();
    Harness {
        _dir: dir,
        host,
        fake,
        source,
    }
}

fn frame(source: &ThreadId, key: &str, title: Option<&str>, worktree: bool) -> ClientFrame {
    let mut value = serde_json::json!({
        "type": "fork_thread", "reqId": "r", "clientRequestId": key,
        "threadId": source
    });
    if let Some(title) = title {
        value["title"] = title.into();
    }
    if worktree {
        value["worktree"] = serde_json::json!({});
    }
    serde_json::from_value(value).unwrap()
}

#[tokio::test]
async fn worktree_fork_prepares_carried_content_before_first_run() {
    let t = harness_with_git(true).await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "changed\n").unwrap();
    std::fs::write(repo.join("new"), "new\n").unwrap();
    let request = frame(&t.source, "worktree-success", None, true);
    let id = t
        .host
        .command(request.clone())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_eq!(
        t.host.command(request).await.unwrap().thread_id,
        Some(id.clone())
    );
    let card = t.host.store().card(&id).unwrap();
    assert_eq!(
        card.workspace.unwrap().preparation,
        Some(goat2_contracts::WorktreePreparation::Preparing)
    );
    send_input(&t, &id, "worktree-first", "hello").await;
    wait_for("fork first run", || {
        t.fake
            .turn_attempts()
            .iter()
            .any(|(thread, _)| thread == &id)
    })
    .await;
    let workspace = t.host.store().card(&id).unwrap().workspace.unwrap();
    assert_eq!(
        workspace.preparation,
        Some(goat2_contracts::WorktreePreparation::Ready)
    );
    let path = std::path::PathBuf::from(workspace.worktree_path.unwrap());
    assert_eq!(std::fs::read(path.join("tracked")).unwrap(), b"changed\n");
    assert_eq!(std::fs::read(path.join("new")).unwrap(), b"new\n");
    assert_eq!(std::fs::read(repo.join("tracked")).unwrap(), b"changed\n");
}

#[tokio::test]
async fn worktree_fork_without_uncommitted_changes_starts_clean() {
    let t = harness_with_git(true).await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "changed\n").unwrap();
    std::fs::write(repo.join("new"), "new\n").unwrap();
    let request = serde_json::from_value(serde_json::json!({
        "type":"fork_thread", "reqId":"r", "clientRequestId":"clean-fork",
        "threadId":t.source, "worktree":{"includeUncommitted":false}
    }))
    .unwrap();
    let id = t.host.command(request).await.unwrap().thread_id.unwrap();
    send_input(&t, &id, "clean-first", "hello").await;
    wait_for("clean fork first run", || {
        t.fake
            .turn_attempts()
            .iter()
            .any(|(thread, _)| thread == &id)
    })
    .await;
    let workspace = t.host.store().card(&id).unwrap().workspace.unwrap();
    let path = std::path::PathBuf::from(workspace.worktree_path.unwrap());
    assert_eq!(std::fs::read(path.join("tracked")).unwrap(), b"base\n");
    assert!(!path.join("new").exists());
    assert_eq!(std::fs::read(repo.join("tracked")).unwrap(), b"changed\n");
}

#[tokio::test]
async fn worktree_fork_retains_snapshot_across_restart() {
    let t = harness_with_git(true).await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "captured\n").unwrap();
    let id = t
        .host
        .command(frame(&t.source, "restart-carry", None, true))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    t.host.shutdown().await;
    std::fs::write(repo.join("tracked"), "later\n").unwrap();
    let opts = HostOptions::new(
        t._dir.path().to_path_buf(),
        2,
        "token".into(),
        "/tmp".into(),
    );
    let host = Host::open(
        opts,
        t.host.store().clone(),
        Arc::new(t.fake.clone()),
        StallRecorder::open(t._dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let restarted = Harness {
        _dir: t._dir,
        host,
        fake: t.fake,
        source: t.source,
    };
    send_input(&restarted, &id, "after-restart-carry", "hello").await;
    wait_for("interrupted preparation", || {
        restarted
            .host
            .store()
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .preparation
            == Some(goat2_contracts::WorktreePreparation::Failed)
    })
    .await;
    restarted
        .host
        .command(ClientFrame::RetryThread {
            req_id: "r".into(),
            client_request_id: "retry-carry".into(),
            thread_id: id.clone(),
        })
        .await
        .unwrap();
    wait_for("carried fork run", || {
        restarted
            .fake
            .turn_attempts()
            .iter()
            .any(|(thread, _)| thread == &id)
    })
    .await;
    let workspace = restarted.host.store().card(&id).unwrap().workspace.unwrap();
    let path = std::path::PathBuf::from(workspace.worktree_path.unwrap());
    assert_eq!(std::fs::read(path.join("tracked")).unwrap(), b"captured\n");
    assert_eq!(std::fs::read(repo.join("tracked")).unwrap(), b"later\n");
}

#[tokio::test]
async fn worktree_fork_replays_when_recording_stopped_after_card_creation() {
    let t = harness_with_git(true).await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "captured\n").unwrap();
    let request = frame(&t.source, "record-gap", None, true);
    let id = t
        .host
        .command(request.clone())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let lines = t.host.store().read_after(&id, 0).unwrap();
    let LogEvent::ThreadCreated(created) = &lines[0].event else {
        panic!("missing thread.created")
    };
    let created = created.clone();
    t.host.shutdown().await;
    t.host.store().delete(&id).unwrap();
    t.host.store().create(&id, created).unwrap();
    let opts = HostOptions::new(
        t._dir.path().to_path_buf(),
        2,
        "token".into(),
        "/tmp".into(),
    );
    let host = Host::open(
        opts,
        t.host.store().clone(),
        Arc::new(t.fake.clone()),
        StallRecorder::open(t._dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let restarted = Harness {
        _dir: t._dir,
        host,
        fake: t.fake,
        source: t.source,
    };
    assert_eq!(
        restarted.host.command(request).await.unwrap().thread_id,
        Some(id.clone())
    );
    send_input(&restarted, &id, "gap-first", "hello").await;
    wait_for("interrupted fork", || {
        restarted
            .host
            .store()
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .preparation
            == Some(goat2_contracts::WorktreePreparation::Failed)
    })
    .await;
    restarted
        .host
        .command(ClientFrame::RetryThread {
            req_id: "r".into(),
            client_request_id: "gap-retry".into(),
            thread_id: id.clone(),
        })
        .await
        .unwrap();
    wait_for("fork run after gap", || {
        restarted
            .fake
            .turn_attempts()
            .iter()
            .any(|(thread, _)| thread == &id)
    })
    .await;
    let path = restarted
        .host
        .store()
        .card(&id)
        .unwrap()
        .workspace
        .unwrap()
        .worktree_path
        .unwrap();
    assert_eq!(
        std::fs::read(std::path::Path::new(&path).join("tracked")).unwrap(),
        b"captured\n"
    );
}

#[tokio::test]
async fn worktree_fork_reuses_launch_saved_before_card() {
    let t = harness_with_git(true).await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "first\n").unwrap();
    let request = frame(&t.source, "pre-card-gap", None, true);
    let id = t
        .host
        .command(request.clone())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let refs_before = std::process::Command::new("git")
        .current_dir(&repo)
        .args([
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/goat/snapshots",
        ])
        .output()
        .unwrap()
        .stdout;
    assert_eq!(String::from_utf8_lossy(&refs_before).lines().count(), 1);
    t.host.shutdown().await;
    t.host.store().delete(&id).unwrap();
    std::fs::write(repo.join("tracked"), "second\n").unwrap();
    let opts = HostOptions::new(
        t._dir.path().to_path_buf(),
        2,
        "token".into(),
        "/tmp".into(),
    );
    let host = Host::open(
        opts,
        t.host.store().clone(),
        Arc::new(t.fake.clone()),
        StallRecorder::open(t._dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let restarted = Harness {
        _dir: t._dir,
        host,
        fake: t.fake,
        source: t.source,
    };
    assert_eq!(
        restarted.host.command(request).await.unwrap().thread_id,
        Some(id.clone())
    );
    let refs_after = std::process::Command::new("git")
        .current_dir(&repo)
        .args([
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/goat/snapshots",
        ])
        .output()
        .unwrap()
        .stdout;
    assert_eq!(refs_before, refs_after);
    send_input(&restarted, &id, "pre-card-first", "hello").await;
    wait_for("fork after pre-card interruption", || {
        restarted
            .fake
            .turn_attempts()
            .iter()
            .any(|(thread, _)| thread == &id)
    })
    .await;
    let path = restarted
        .host
        .store()
        .card(&id)
        .unwrap()
        .workspace
        .unwrap()
        .worktree_path
        .unwrap();
    assert_eq!(
        std::fs::read(std::path::Path::new(&path).join("tracked")).unwrap(),
        b"first\n"
    );
}

#[tokio::test]
async fn startup_cleans_expired_orphan_fork_without_touching_live_launch() {
    let t = harness_with_git(true).await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "changed\n").unwrap();
    let orphan = t
        .host
        .command(frame(&t.source, "orphan-old", None, true))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let live = t
        .host
        .command(frame(&t.source, "live-old", None, true))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    t.host.shutdown().await;
    t.host.store().delete(&orphan).unwrap();
    let launch = |id: &ThreadId| {
        t._dir
            .path()
            .join("worktree-launch")
            .join(format!("{}.json", id.as_str()))
    };
    for id in [&orphan, &live] {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(launch(id))
            .unwrap();
        file.set_times(
            std::fs::FileTimes::new()
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(25 * 60 * 60)),
        )
        .unwrap();
    }
    let opts = HostOptions::new(
        t._dir.path().to_path_buf(),
        2,
        "token".into(),
        "/tmp".into(),
    );
    let host = Host::open(
        opts,
        t.host.store().clone(),
        Arc::new(t.fake.clone()),
        StallRecorder::open(t._dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let refs = std::process::Command::new("git")
                .current_dir(&repo)
                .args(["for-each-ref", "--format=%(refname)", "refs/goat/snapshots"])
                .output()
                .unwrap();
            assert!(refs.status.success());
            if !launch(&orphan).exists()
                && String::from_utf8_lossy(&refs.stdout).lines().count() == 1
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("orphan cleanup finishes");
    assert!(!launch(&orphan).exists());
    assert!(launch(&live).exists());
    let refs = std::process::Command::new("git")
        .current_dir(&repo)
        .args(["for-each-ref", "--format=%(refname)", "refs/goat/snapshots"])
        .output()
        .unwrap();
    assert!(refs.status.success());
    assert_eq!(String::from_utf8_lossy(&refs.stdout).lines().count(), 1);
}

#[tokio::test]
async fn startup_cleans_unreferenced_old_snapshot_but_keeps_live_snapshot() {
    let t = harness_with_git(true).await;
    let repo = t._dir.path().join("repo");
    let live = t
        .host
        .command(frame(&t.source, "live-old-ref", None, true))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let mut launch = goat2_host::worktree::wiring::load_launch(t._dir.path(), &live)
        .unwrap()
        .unwrap();
    let live_ref = launch.extras.carry_snapshot.clone().unwrap();
    let orphan_ref = "refs/goat/snapshots/fork-11111111-1111-4111-8111-111111111111";
    let output = std::process::Command::new("git")
        .current_dir(&repo)
        .args([
            "commit-tree",
            "HEAD^{tree}",
            "-p",
            "HEAD",
            "-m",
            "old snapshot",
        ])
        .env("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
        .output()
        .unwrap();
    assert!(output.status.success());
    let oid = String::from_utf8(output.stdout).unwrap().trim().to_owned();
    for reference in [orphan_ref, live_ref.as_str()] {
        assert!(
            std::process::Command::new("git")
                .current_dir(&repo)
                .args(["update-ref", reference, &oid])
                .status()
                .unwrap()
                .success()
        );
    }
    launch.fork_admission.as_mut().unwrap().snapshot_oid = Some(oid.clone());
    launch.extras.carry_snapshot_oid = Some(oid);
    goat2_host::worktree::wiring::save_launch(t._dir.path(), &live, &launch).unwrap();
    t.host.shutdown().await;
    let opts = HostOptions::new(
        t._dir.path().to_path_buf(),
        2,
        "token".into(),
        "/tmp".into(),
    );
    let host = Host::open(
        opts,
        t.host.store().clone(),
        Arc::new(t.fake.clone()),
        StallRecorder::open(t._dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let exists = std::process::Command::new("git")
                .current_dir(&repo)
                .args(["show-ref", "--verify", "--quiet", orphan_ref])
                .status()
                .unwrap()
                .success();
            if !exists {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("orphan ref is cleaned");
    assert!(
        std::process::Command::new("git")
            .current_dir(&repo)
            .args(["show-ref", "--verify", "--quiet", &live_ref])
            .status()
            .unwrap()
            .success()
    );
}

#[tokio::test]
async fn startup_finds_orphan_snapshot_after_source_and_launch_are_removed() {
    let t = harness_with_git(true).await;
    let repo = t._dir.path().join("repo");
    let linked = t._dir.path().join("source-worktree");
    assert!(
        std::process::Command::new("git")
            .current_dir(&repo)
            .args([
                "worktree",
                "add",
                "-q",
                "-b",
                "source-linked",
                linked.to_str().unwrap(),
                "HEAD"
            ])
            .status()
            .unwrap()
            .success()
    );
    let workspace = goat2_contracts::ThreadWorkspace {
        mode: goat2_contracts::ThreadEnvMode::Worktree,
        root: repo.to_string_lossy().into_owned(),
        worktree_path: Some(linked.to_string_lossy().into_owned()),
        branch: Some("source-linked".into()),
        base_ref: Some("main".into()),
        managed: false,
        preparation: None,
        note: None,
        repository: None,
        same_repository: None,
    };
    t.host
        .store()
        .append(
            &t.source,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    workspace: Some(Some(workspace)),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
    let id = t
        .host
        .command(frame(&t.source, "orphan-no-source", None, true))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let launch = goat2_host::worktree::wiring::load_launch(t._dir.path(), &id)
        .unwrap()
        .unwrap();
    let reference = launch.extras.carry_snapshot.unwrap();
    let registry = t._dir.path().join("fork-snapshot-repositories");
    let records: Vec<_> = std::fs::read_dir(&registry)
        .unwrap()
        .map(|e| e.unwrap())
        .collect();
    assert_eq!(records.len(), 1);
    let recorded: std::path::PathBuf =
        serde_json::from_slice(&std::fs::read(records[0].path()).unwrap()).unwrap();
    assert_eq!(recorded, std::fs::canonicalize(repo.join(".git")).unwrap());
    let output = std::process::Command::new("git")
        .current_dir(&repo)
        .args([
            "commit-tree",
            "HEAD^{tree}",
            "-p",
            "HEAD",
            "-m",
            "old snapshot",
        ])
        .env("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
        .output()
        .unwrap();
    assert!(output.status.success());
    let oid = String::from_utf8(output.stdout).unwrap().trim().to_owned();
    assert!(
        std::process::Command::new("git")
            .current_dir(&repo)
            .args(["update-ref", &reference, &oid])
            .status()
            .unwrap()
            .success()
    );
    let listing = std::process::Command::new("git")
        .current_dir(&recorded)
        .args([
            "for-each-ref",
            "--format=%(refname)%09%(objectname)%09%(committerdate:unix)",
            "refs/goat/snapshots/",
        ])
        .output()
        .unwrap();
    assert!(
        listing.status.success(),
        "{}",
        String::from_utf8_lossy(&listing.stderr)
    );
    assert!(String::from_utf8_lossy(&listing.stdout).contains(&reference));
    let git_listing = goat2_host::worktree::git::Git::default()
        .run(
            "test",
            &recorded,
            &[
                "--git-dir=.",
                "for-each-ref",
                "--format=%(refname)%09%(objectname)%09%(committerdate:unix)",
                "refs/goat/snapshots/",
            ],
            goat2_host::worktree::git::GitOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(git_listing.stdout, String::from_utf8_lossy(&listing.stdout));
    goat2_host::worktree::git::complete("test", &recorded, &git_listing).unwrap();
    t.host.shutdown().await;
    t.host.store().delete(&id).unwrap();
    t.host.store().delete(&t.source).unwrap();
    assert!(
        std::process::Command::new("git")
            .current_dir(&repo)
            .args(["worktree", "remove", "--force", linked.to_str().unwrap()])
            .status()
            .unwrap()
            .success()
    );
    std::fs::remove_file(
        t._dir
            .path()
            .join("worktree-launch")
            .join(format!("{}.json", id.as_str())),
    )
    .unwrap();
    let opts = HostOptions::new(
        t._dir.path().to_path_buf(),
        2,
        "token".into(),
        "/tmp".into(),
    );
    let host = Host::open(
        opts,
        t.host.store().clone(),
        Arc::new(t.fake.clone()),
        StallRecorder::open(t._dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let exists = std::process::Command::new("git")
                .current_dir(&repo)
                .args(["show-ref", "--verify", "--quiet", &reference])
                .status()
                .unwrap()
                .success();
            if !exists {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("orphan ref is cleaned after source deletion");
    host.shutdown().await;
}

#[tokio::test]
async fn fork_launch_save_failure_creates_no_card_or_snapshot() {
    let t = harness_with_git(true).await;
    let repo = t._dir.path().join("repo");
    std::fs::write(repo.join("tracked"), "changed\n").unwrap();
    use sha2::{Digest, Sha256};
    let hash: String = Sha256::digest(b"save-fails")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let launch_dir = t._dir.path().join("worktree-launch");
    std::fs::create_dir_all(launch_dir.join(format!("thr_fork_{}.json.partial", &hash[..24])))
        .unwrap();
    let before = t.host.store().cards().len();
    let err = t
        .host
        .command(frame(&t.source, "save-fails", None, true))
        .await
        .unwrap_err();
    assert_eq!(err.message, "cannot save fork workspace");
    assert_eq!(t.host.store().cards().len(), before);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let output = std::process::Command::new("git")
                .current_dir(&repo)
                .args(["for-each-ref", "--format=%(refname)", "refs/goat/snapshots"])
                .output()
                .unwrap();
            assert!(output.status.success());
            if output.stdout.is_empty() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("snapshot cleanup completes");
}

#[tokio::test]
async fn worktree_fork_missing_launch_refuses_to_run() {
    let t = harness_with_git(true).await;
    let request = frame(&t.source, "missing-launch", None, true);
    let id = t
        .host
        .command(request.clone())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    t.host.shutdown().await;
    std::fs::remove_file(
        t._dir
            .path()
            .join("worktree-launch")
            .join(format!("{}.json", id.as_str())),
    )
    .unwrap();
    let opts = HostOptions::new(
        t._dir.path().to_path_buf(),
        2,
        "token".into(),
        "/tmp".into(),
    );
    let host = Host::open(
        opts,
        t.host.store().clone(),
        Arc::new(t.fake.clone()),
        StallRecorder::open(t._dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let restarted = Harness {
        _dir: t._dir,
        host,
        fake: t.fake,
        source: t.source,
    };
    let err = restarted.host.command(request).await.unwrap_err();
    assert!(err.message.contains("saved worktree launch is missing"));
    send_input(&restarted, &id, "missing-first", "hello").await;
    wait_for("missing launch failure", || {
        restarted
            .host
            .store()
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .preparation
            == Some(goat2_contracts::WorktreePreparation::Failed)
    })
    .await;
    assert!(
        !restarted
            .fake
            .turn_attempts()
            .iter()
            .any(|(thread, _)| thread == &id)
    );
}

#[tokio::test]
async fn fork_command_native_success_and_replay_after_source_deletion() {
    let t = harness().await;
    let returned = EngineRef {
        driver: EngineDriver::Codex,
        id: "native-target".into(),
    };
    t.fake.set_fork_result(Ok(returned.clone()));
    let request = frame(&t.source, "native-key", None, false);
    let target = t
        .host
        .command(request.clone())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let specs = t.fake.fork_specs();
    assert_eq!(specs.len(), 1);
    assert_eq!(specs[0].source.id, "native-source");
    assert_eq!(specs[0].source_turn, None);
    assert_eq!(specs[0].target_thread_id, target);
    let source_card = t.host.store().card(&t.source).unwrap();
    assert_eq!(specs[0].target_engine.cwd, source_card.engine.cwd);
    let card = t.host.store().card(&target).unwrap();
    assert_eq!(card.engine_ref, Some(returned));
    assert_eq!(card.forked_from.unwrap().thread_id, t.source);
    assert!(
        !t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Start { thread_id, .. } if thread_id == &target))
    );
    t.host.store().delete(&t.source).unwrap();
    assert_eq!(
        t.host.command(request).await.unwrap().thread_id,
        Some(target)
    );
    assert_eq!(t.fake.fork_specs().len(), 1);
    assert_eq!(
        t.host
            .command(frame(&t.source, "native-key", Some("different"), false))
            .await
            .unwrap_err()
            .reason,
        "idempotency_conflict"
    );
}

#[tokio::test]
async fn fork_unavailable_refusals_are_retried_with_same_key() {
    use sha2::{Digest, Sha256};
    let t = harness().await;
    let side = ThreadId::new("side-source");
    let source_card = t.host.store().card(&t.source).unwrap();
    let create = |side_chat_of| ThreadCreated {
        kind: ThreadKind::User,
        title: "test".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        side_chat_of,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: source_card.engine.clone(),
        follow_up_mode: FollowUpMode::Steer,
    };
    t.host
        .store()
        .create(&side, create(Some(t.source.clone())))
        .unwrap();
    let request = frame(&side, "side-retry", None, false);
    assert_eq!(
        t.host.command(request.clone()).await.unwrap_err().reason,
        "not_available"
    );
    t.host.store().delete(&side).unwrap();
    assert_eq!(
        t.host.command(request).await.unwrap_err().reason,
        "thread_not_found"
    );

    let key = "worktree-retry";
    let request = frame(&t.source, key, None, true);
    assert_eq!(
        t.host.command(request.clone()).await.unwrap_err().reason,
        "not_available"
    );
    let digest = Sha256::digest(key.as_bytes());
    let hash: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let target = ThreadId::new(format!("thr_fork_{}", &hash[..24]));
    t.host.store().create(&target, create(None)).unwrap();
    assert_eq!(
        t.host.command(request).await.unwrap_err().reason,
        "idempotency_conflict"
    );
}

#[tokio::test]
async fn fork_command_worktree_and_native_uncertainty_do_not_create_target() {
    let t = harness().await;
    let initial_cards = t.host.store().cards().len();
    assert_eq!(
        t.host
            .command(frame(&t.source, "worktree", None, true))
            .await
            .unwrap_err()
            .reason,
        "not_available"
    );
    assert!(t.fake.fork_specs().is_empty());
    t.fake.set_fork_result(Err(EngineError::Refused {
        reason: goat2_engine_api::RefusalReason::Permission,
        message: "provider details".into(),
    }));
    let refused = t
        .host
        .command(frame(&t.source, "refused", None, false))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "not_allowed");
    assert_eq!(refused.message, "native fork was refused by the provider");
    assert_eq!(t.host.store().cards().len(), initial_cards);
    for (key, result) in [
        ("transport", Err(EngineError::Transport("lost".into()))),
        (
            "invalid",
            Ok(EngineRef {
                driver: EngineDriver::Codex,
                id: " ".into(),
            }),
        ),
    ] {
        t.fake.set_fork_result(result);
        assert_eq!(
            t.host
                .command(frame(&t.source, key, None, false))
                .await
                .unwrap_err()
                .reason,
            "unknown_outcome"
        );
        assert_eq!(t.host.store().cards().len(), initial_cards);
    }
}

async fn wait_for(what: &str, condition: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out: {what}"));
}

async fn send_input(t: &Harness, id: &ThreadId, key: &str, text: &str) {
    let frame = serde_json::from_value(serde_json::json!({
        "type": "send_input", "reqId": "r", "clientRequestId": key,
        "threadId": id, "text": text, "mode": "followup"
    }))
    .unwrap();
    t.host.command(frame).await.unwrap();
}

fn resend(t: &Harness, id: &ThreadId) -> Option<goat2_contracts::RequestOpened> {
    t.host
        .store()
        .fold(id)
        .unwrap()
        .open_requests
        .into_iter()
        .find(|r| r.kind == goat2_contracts::RequestKind::Resend)
}

async fn resolve_resend(t: &Harness, id: &ThreadId, key: &str) {
    let request = resend(t, id).unwrap();
    t.host
        .command(ClientFrame::ResolveRequest {
            req_id: "r".into(),
            client_request_id: key.into(),
            thread_id: id.clone(),
            request_id: request.request_id,
            outcome: goat2_contracts::RequestOutcome::Resend,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn fork_portable_accepts_long_nonvisible_history() {
    let t = harness().await;
    let events = (0..4201)
        .map(|_| {
            LogEvent::ThreadChanged(Box::new(goat2_contracts::ThreadChanged {
                title: Some("history".into()),
                ..Default::default()
            }))
        })
        .collect();
    t.host.store().append(&t.source, events).unwrap();
    let target = t
        .host
        .command(frame(&t.source, "long-portable", None, false))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert!(t.host.store().card(&target).unwrap().engine_ref.is_none());
}

#[tokio::test]
async fn fork_portable_decline_retries_context_then_omits_after_acceptance() {
    let t = harness().await;
    let target = t
        .host
        .command(frame(&t.source, "portable", None, false))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_eq!(t.fake.fork_specs().len(), 1);
    assert!(t.host.store().card(&target).unwrap().engine_ref.is_none());
    t.fake.push_turn_result(
        &target,
        goat2_host::engine::TurnStartResult::Declined {
            reason: "declined".into(),
        },
    );
    send_input(&t, &target, "first-input", "first user text").await;
    wait_for("declined with resend", || resend(&t, &target).is_some()).await;
    let first = t
        .fake
        .turn_attempts()
        .into_iter()
        .find(|(id, _)| id == &target)
        .unwrap()
        .1;
    assert_eq!(first.len(), 2);
    assert!(first[0].contains("distinct source history"), "{}", first[0]);
    assert_eq!(first[1], "first user text");
    let accepted_count = t
        .host
        .store()
        .read_after(&target, 0)
        .unwrap()
        .iter()
        .filter(|line| matches!(line.event, LogEvent::InputAccepted(_)))
        .count();
    assert_eq!(accepted_count, 1);
    resolve_resend(&t, &target, "retry").await;
    wait_for("retry accepted", || {
        t.fake
            .turn_attempts()
            .iter()
            .filter(|(id, _)| id == &target)
            .count()
            == 2
    })
    .await;
    let attempts = t.fake.turn_attempts();
    let second = &attempts
        .iter()
        .filter(|(id, _)| id == &target)
        .collect::<Vec<_>>()[1]
        .1;
    assert_eq!(second, &first);
    wait_for("retry finished", || t.host.store().read_after(&target, 0).unwrap().iter().any(|line| matches!(&line.event, LogEvent::RunFinished(f) if f.outcome == RunOutcome::Completed))).await;
    send_input(&t, &target, "second-input", "second user text").await;
    wait_for("second turn", || {
        t.fake
            .turn_attempts()
            .iter()
            .filter(|(id, _)| id == &target)
            .count()
            == 3
    })
    .await;
    let attempts = t.fake.turn_attempts();
    let third = &attempts
        .iter()
        .filter(|(id, _)| id == &target)
        .collect::<Vec<_>>()[2]
        .1;
    assert_eq!(third, &vec!["second user text".to_string()]);
}

#[tokio::test]
async fn fork_completed_target_starts_after_actor_restart_without_reading_large_log() {
    let t = harness().await;
    let target = t
        .host
        .command(frame(&t.source, "restart-portable", None, false))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    send_input(&t, &target, "first-before-restart", "first").await;
    wait_for("first run finished", || {
        t.host.store().card(&target).is_some_and(|card| {
            card.latest_run_outcome == Some(goat2_contracts::LatestRunOutcome::Completed)
        })
    })
    .await;
    let events = (0..4200)
        .map(|_| {
            LogEvent::ThreadChanged(Box::new(goat2_contracts::ThreadChanged {
                title: Some("history".into()),
                ..Default::default()
            }))
        })
        .collect();
    t.host.store().append(&target, events).unwrap();
    t.host.shutdown().await;
    let opts = HostOptions::new(
        t._dir.path().to_path_buf(),
        2,
        "token".into(),
        "/tmp".into(),
    );
    let stall = StallRecorder::open(t._dir.path()).unwrap();
    let host = Host::open(
        opts,
        t.host.store().clone(),
        Arc::new(t.fake.clone()),
        stall,
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let restarted = Harness {
        _dir: t._dir,
        host,
        fake: t.fake,
        source: t.source,
    };
    send_input(&restarted, &target, "after-restart", "second").await;
    wait_for("second turn after actor restart", || {
        restarted
            .fake
            .turn_attempts()
            .iter()
            .filter(|(id, _)| id == &target)
            .count()
            == 2
    })
    .await;
    let attempts = restarted.fake.turn_attempts();
    let second = &attempts
        .iter()
        .filter(|(id, _)| id == &target)
        .collect::<Vec<_>>()[1]
        .1;
    assert_eq!(second, &vec!["second".to_string()]);
}

#[tokio::test]
async fn fork_missing_source_fails_and_resend_retries_without_engine_turn() {
    let t = harness().await;
    let target = t
        .host
        .command(frame(&t.source, "missing-history", None, false))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    t.host.store().delete(&t.source).unwrap();
    send_input(&t, &target, "input", "recover me").await;
    wait_for("source error and resend", || resend(&t, &target).is_some()).await;
    let fold = t.host.store().fold(&target).unwrap();
    assert!(
        fold.held_inputs
            .iter()
            .flat_map(|h| &h.inputs)
            .any(|q| q.text == "recover me")
    );
    let events = t.host.store().read_after(&target, 0).unwrap();
    assert!(events.iter().any(
        |line| matches!(&line.event, LogEvent::RunFinished(f) if f.outcome == RunOutcome::Failed)
    ));
    assert!(!t.fake.turn_attempts().iter().any(|(id, _)| id == &target));
    send_input(&t, &target, "still-held", "also held").await;
    assert_eq!(
        t.host
            .store()
            .read_after(&target, 0)
            .unwrap()
            .iter()
            .filter(|line| matches!(line.event, LogEvent::RunStarted(_)))
            .count(),
        1
    );
    resolve_resend(&t, &target, "resend-missing").await;
    wait_for("second source error", || t.host.store().read_after(&target, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::RunFinished(f) if f.outcome == RunOutcome::Failed)).count() == 2).await;
    assert!(resend(&t, &target).is_some());
    assert!(!t.fake.turn_attempts().iter().any(|(id, _)| id == &target));
}

#[tokio::test]
async fn fork_native_hold_queues_source_until_released() {
    let t = harness().await;
    t.fake.set_fork_result(Ok(EngineRef {
        driver: EngineDriver::Codex,
        id: "target".into(),
    }));
    let hold = t.fake.hold_forks();
    let host = t.host.clone();
    let request = frame(&t.source, "held", None, false);
    let task = tokio::spawn(async move { host.command(request).await });
    wait_for("native effect entered", || t.fake.fork_specs().len() == 1).await;
    send_input(&t, &t.source, "queued", "after fork").await;
    assert!(!t.fake.turn_attempts().iter().any(|(id, _)| id == &t.source));
    hold.release();
    task.await.unwrap().unwrap();
    wait_for("source starts after release", || {
        t.fake.turn_attempts().iter().any(|(id, _)| id == &t.source)
    })
    .await;
}

#[tokio::test]
async fn fork_native_timeout_releases_source_hold() {
    let t = harness().await;
    let _hold = t.fake.hold_forks();
    let host = t.host.clone();
    let request = frame(&t.source, "timeout", None, false);
    let task = tokio::spawn(async move { host.command(request).await });
    wait_for("native effect entered", || t.fake.fork_specs().len() == 1).await;
    send_input(&t, &t.source, "queued-timeout", "after timeout").await;
    assert!(!t.fake.turn_attempts().iter().any(|(id, _)| id == &t.source));
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    let result = tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .expect("fork must answer")
        .unwrap();
    assert_eq!(result.unwrap_err().reason, "unknown_outcome");
    tokio::time::resume();
    wait_for("source starts after timeout", || {
        t.fake.turn_attempts().iter().any(|(id, _)| id == &t.source)
    })
    .await;
}

#[tokio::test]
async fn fork_native_abort_releases_source_hold() {
    let t = harness().await;
    let _hold = t.fake.hold_forks();
    let host = t.host.clone();
    let request = frame(&t.source, "abort", None, false);
    let task = tokio::spawn(async move { host.command(request).await });
    wait_for("native effect entered", || t.fake.fork_specs().len() == 1).await;
    send_input(&t, &t.source, "queued-abort", "after abort").await;
    assert!(!t.fake.turn_attempts().iter().any(|(id, _)| id == &t.source));
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    wait_for("source starts after abort", || {
        t.fake.turn_attempts().iter().any(|(id, _)| id == &t.source)
    })
    .await;
}

#[tokio::test]
async fn fork_concurrent_same_key_replays_one_native_effect() {
    let t = harness().await;
    t.fake.set_fork_result(Ok(EngineRef {
        driver: EngineDriver::Codex,
        id: "concurrent-target".into(),
    }));
    let hold = t.fake.hold_forks();
    let request = frame(&t.source, "same-key", None, false);
    let first_host = t.host.clone();
    let first_request = request.clone();
    let first = tokio::spawn(async move { first_host.command(first_request).await });
    wait_for("first native call", || t.fake.fork_specs().len() == 1).await;
    let second_host = t.host.clone();
    let second = tokio::spawn(async move { second_host.command(request).await });
    assert_eq!(
        t.host
            .command(frame(&t.source, "same-key", Some("different"), false))
            .await
            .unwrap_err()
            .reason,
        "idempotency_conflict"
    );
    hold.release();
    let first_target = first.await.unwrap().unwrap().thread_id;
    let second_target = second.await.unwrap().unwrap().thread_id;
    assert_eq!(first_target, second_target);
    assert_eq!(t.fake.fork_specs().len(), 1);
}

#[tokio::test]
async fn fork_committed_replay_survives_restart_and_source_deletion() {
    let t = harness().await;
    t.fake.set_fork_result(Ok(EngineRef {
        driver: EngineDriver::Codex,
        id: "restart-target".into(),
    }));
    let title = "private restart title";
    let request = frame(&t.source, "restart-key", Some(title), false);
    let target = t
        .host
        .command(request.clone())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let creation_hash = |host: &Host| {
        let lines = host.store().read_after(&target, 0).unwrap();
        let first = lines.first().unwrap();
        assert_eq!(first.seq, 1);
        let LogEvent::ThreadCreated(created) = &first.event else {
            panic!("first event must be thread.created");
        };
        let hash = created.request_hash.as_ref().unwrap();
        assert_eq!(hash.len(), 64);
        assert!(
            hash.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert!(!hash.contains(title));
        hash.clone()
    };
    let before_restart = creation_hash(&t.host);
    t.host.store().delete(&t.source).unwrap();
    t.host.shutdown().await;
    let Harness {
        _dir: dir,
        host: old_host,
        fake,
        source: _,
    } = t;
    drop(old_host);
    let path = dir.path();
    let (store, report) = LaneAStore::open(path).unwrap();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let options = HostOptions::new(path.to_path_buf(), 2, "token".into(), "/tmp".into());
    let host = Host::open(
        options,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(path).unwrap(),
    )
    .unwrap();
    host.start(&settled).await.unwrap();
    assert_eq!(
        host.command(request).await.unwrap().thread_id,
        Some(target.clone())
    );
    assert_eq!(creation_hash(&host), before_restart);
    assert_eq!(fake.fork_specs().len(), 1);
}

#[tokio::test]
async fn fork_historical_native_uses_old_ref_and_turn_without_head_hold() {
    let t = harness().await;
    let mut caps: ProviderCapabilities = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/provider_capabilities/example.json"
    ))
    .unwrap();
    caps.identity.native_thread_ids = NativeRefStrength::Strong;
    caps.identity.native_turn_ids = NativeRefStrength::Strong;
    caps.threads.can_fork_thread = true;
    caps.threads.can_fork_from_turn = true;
    caps.threads.can_fork_while_source_running = Some(false);
    caps.context.accepts_synthetic_user_context = true;
    caps.context.can_consume_handoff_summaries = true;
    caps.context.supports_full_thread_handoff = true;
    t.fake.set_fork_capabilities(caps);
    let newer_ref = EngineRef {
        driver: EngineDriver::Codex,
        id: "newer-source".into(),
    };
    t.host
        .store()
        .append(
            &t.source,
            vec![
                LogEvent::RunStarted(RunStarted {
                    run_id: RunId::new("newer"),
                    input_ids: vec![],
                    generation: 2,
                    engine_ref: Some(newer_ref.clone()),
                }),
                LogEvent::RunAccepted(RunAccepted {
                    run_id: RunId::new("newer"),
                    engine_turn_ref: EngineTurnRef {
                        driver: EngineDriver::Codex,
                        id: "newer-turn".into(),
                    },
                }),
                LogEvent::RunFinished(RunFinished {
                    run_id: RunId::new("newer"),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                }),
            ],
        )
        .unwrap();
    assert_eq!(
        t.host.store().card(&t.source).unwrap().engine_ref,
        Some(newer_ref)
    );
    let target_ref = EngineRef {
        driver: EngineDriver::Codex,
        id: "historical-target".into(),
    };
    t.fake.set_fork_result(Ok(target_ref.clone()));
    let hold = t.fake.hold_forks();
    let request: ClientFrame = serde_json::from_value(serde_json::json!({
        "type":"fork_thread", "reqId":"r", "clientRequestId":"historical-key",
        "threadId":t.source, "runId":"run"
    }))
    .unwrap();
    let host = t.host.clone();
    let task = tokio::spawn(async move { host.command(request).await });
    wait_for("historical native call", || t.fake.fork_specs().len() == 1).await;
    let spec = &t.fake.fork_specs()[0];
    assert_eq!(spec.source.id, "native-source");
    assert_eq!(spec.source_turn.as_ref().unwrap().id, "turn");
    send_input(&t, &t.source, "historical-followup", "source continues").await;
    wait_for("historical fork leaves source unheld", || {
        t.fake.turn_attempts().iter().any(|(id, _)| id == &t.source)
    })
    .await;
    hold.release();
    let target = task.await.unwrap().unwrap().thread_id.unwrap();
    assert_eq!(
        t.host.store().card(&target).unwrap().engine_ref,
        Some(target_ref)
    );
    assert_eq!(t.fake.fork_specs().len(), 1);
}

#[tokio::test]
async fn fork_portable_child_includes_ancestor_and_parent_answer() {
    let t = harness().await;
    let parent = t
        .host
        .command(frame(&t.source, "portable-parent", None, false))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    send_input(&t, &parent, "parent-input", "distinct parent question").await;
    wait_for("portable parent completed", || t.host.store().read_after(&parent, 0).unwrap().iter().any(|line| matches!(&line.event, LogEvent::RunFinished(f) if f.outcome == RunOutcome::Completed))).await;
    let parent_answer = t
        .host
        .store()
        .read_after(&parent, 0)
        .unwrap()
        .into_iter()
        .find_map(|line| match line.event {
            LogEvent::ItemCompleted(item) => match item.item.body {
                goat2_contracts::TurnItemBody::AssistantMessage {
                    phase: Some(goat2_contracts::AssistantMessagePhase::FinalAnswer),
                    text,
                    ..
                } => Some(text),
                _ => None,
            },
            _ => None,
        })
        .expect("parent has a completed answer");
    assert!(parent_answer.contains("distinct parent question"));
    let child = t
        .host
        .command(frame(&parent, "portable-child", None, false))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert!(t.host.store().card(&child).unwrap().engine_ref.is_none());
    send_input(&t, &child, "child-input", "child question").await;
    wait_for("portable child starts", || {
        t.fake.turn_attempts().iter().any(|(id, _)| id == &child)
    })
    .await;
    let attempts = t.fake.turn_attempts();
    let inputs = &attempts.iter().find(|(id, _)| id == &child).unwrap().1;
    assert_eq!(inputs.len(), 2);
    assert!(
        inputs[0].contains("distinct source history"),
        "{}",
        inputs[0]
    );
    let compact_answer = parent_answer
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(inputs[0].contains(&compact_answer), "{}", inputs[0]);
    assert_eq!(inputs[1], "child question");
}

#[tokio::test]
async fn fork_in_flight_conflicts_with_refresh_same_key() {
    let t = harness().await;
    t.fake.set_fork_result(Ok(EngineRef {
        driver: EngineDriver::Codex,
        id: "shared-key-target".into(),
    }));
    let hold = t.fake.hold_forks();
    let host = t.host.clone();
    let request = frame(&t.source, "fork-refresh-key", None, false);
    let task = tokio::spawn(async move { host.command(request).await });
    wait_for("fork in flight", || t.fake.fork_specs().len() == 1).await;
    let refresh: ClientFrame = serde_json::from_value(serde_json::json!({
        "type":"refresh_providers", "reqId":"refresh", "clientRequestId":"fork-refresh-key"
    }))
    .unwrap();
    assert_eq!(
        t.host.command(refresh).await.unwrap_err().reason,
        "idempotency_conflict"
    );
    hold.release();
    task.await.unwrap().unwrap();
    assert_eq!(t.fake.fork_specs().len(), 1);
}
