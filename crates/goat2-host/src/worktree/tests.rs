//! Host-coupled worktree tests (`wiring`, `inventory`, `remove_host`, `Host`) on real temporary
//! git repositories. Pure worktree unit tests live in `crates/goat2-worktree/src/tests.rs`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use super::create::{CreateWorktreeInput, create_worktree, release_worktree};
use super::git::Git;
use super::prep_log::PreparationLog;
use super::setup_script::ProjectScriptSpec;

fn sh(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=GOAT Test",
            "-c",
            "user.email=test@goat.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A repository with one commit on `main`.
fn repo(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::create_dir_all(&path).unwrap();
    sh(&path, &["init", "-q", "-b", "main"]);
    std::fs::write(path.join("README.md"), "hello\n").unwrap();
    sh(&path, &["add", "."]);
    sh(&path, &["commit", "-q", "-m", "init"]);
    path
}

fn input(cwd: &Path, data: &Path, branch: &str) -> CreateWorktreeInput {
    CreateWorktreeInput {
        cwd: cwd.to_path_buf(),
        ref_name: "main".into(),
        new_branch: Some(branch.into()),
        base_ref_name: Some("main".into()),
        path: None,
        worktrees_directory: String::new(),
        default_dir: data.join("worktrees"),
        home: None,
        submodules: None,
        skip_setup_hook: false,
        reuse_existing_branch: false,
        adopt_existing_checkout: true,
        carry_snapshot: None,
        carry_snapshot_oid: None,
    }
}

fn collect() -> (Arc<Mutex<PreparationLog>>, impl Fn(&str) + Send + Sync) {
    let log = Arc::new(Mutex::new(PreparationLog::new()));
    let sink = {
        let log = log.clone();
        move |l: &str| log.lock().unwrap().append(l)
    };
    (log, sink)
}

#[tokio::test]
async fn carry_failure_removes_new_checkout_and_refuses_reused_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    std::fs::write(root.join("README.md"), b"changed\n").unwrap();
    let git = Git::default();
    let (_, sink) = collect();
    for branch in ["new", "added"] {
        if branch == "added" {
            sh(&root, &["branch", branch]);
        }
        let path = dir.path().join(branch);
        let mut request = input(&root, dir.path(), branch);
        request.path = Some(path.clone());
        request.reuse_existing_branch = branch == "added";
        request.carry_snapshot = Some(
            super::carry::capture::capture_snapshot(&git, &root)
                .await
                .unwrap()
                .into_published(),
        );
        request.carry_snapshot_oid = Some(sh(
            &root,
            &["rev-parse", request.carry_snapshot.as_deref().unwrap()],
        ));
        let launch_id = goat2_contracts::ThreadId::new(format!("materialize-{branch}"));
        super::wiring::save_launch(dir.path(), &launch_id, &super::wiring::StoredLaunch {
            strategy: serde_json::from_value(serde_json::json!({"type":"worktree", "baseRef":"main", "branch":branch, "startFromOrigin":false})).unwrap(),
            extras: super::prepare::PrepareExtras { carry_snapshot: request.carry_snapshot.clone(), carry_snapshot_oid: request.carry_snapshot_oid.clone() },
            planned_branch: Some(branch.into()), created: None, fork_admission: None,
        }).unwrap();
        super::carry::fail_after_materialize(&path);
        assert!(create_worktree(&git, &request, &sink).await.is_err());
        let saved = super::wiring::load_launch(dir.path(), &launch_id)
            .unwrap()
            .unwrap();
        assert_eq!(saved.extras.carry_snapshot, request.carry_snapshot);
        assert_eq!(saved.extras.carry_snapshot_oid, request.carry_snapshot_oid);
        assert!(!path.exists());
        assert!(
            sh(&root, &["worktree", "list", "--porcelain"])
                .find(path.to_str().unwrap())
                .is_none()
        );
        assert_eq!(
            sh(&root, &["rev-parse", branch]),
            sh(&root, &["rev-parse", "HEAD"])
        );
        assert!(!sh(&root, &["for-each-ref", "refs/goat/snapshots"]).is_empty());
        request.reuse_existing_branch = true;
        let retried = create_worktree(&git, &request, &sink).await.unwrap();
        assert_eq!(
            std::fs::read(retried.path.join("README.md")).unwrap(),
            b"changed\n"
        );
        let reference = request.carry_snapshot.as_deref().unwrap();
        assert!(!sh(&root, &["for-each-ref", reference]).is_empty());
        sh(
            &root,
            &[
                "update-ref",
                "-d",
                reference,
                retried.carry_snapshot_oid.as_deref().unwrap(),
            ],
        );
        assert!(sh(&root, &["for-each-ref", "refs/goat/snapshots"]).is_empty());
        release_worktree(&git, &root, &retried).await;
    }
    let existing = dir.path().join("existing");
    std::fs::write(root.join(".git/info/exclude"), b"ignored-local\n").unwrap();
    sh(
        &root,
        &[
            "worktree",
            "add",
            "-b",
            "existing",
            existing.to_str().unwrap(),
            "main",
        ],
    );
    std::fs::write(existing.join("ignored-local"), b"keep").unwrap();
    let mut request = input(&root, dir.path(), "existing");
    request.path = Some(existing.clone());
    request.reuse_existing_branch = true;
    let published = super::carry::capture::capture_snapshot(&git, &root)
        .await
        .unwrap()
        .into_published();
    request.carry_snapshot = Some(published.clone());
    let published_oid = sh(&root, &["rev-parse", &published]);
    request.carry_snapshot_oid = Some(published_oid.clone());
    assert!(create_worktree(&git, &request, &sink).await.is_err());
    assert_eq!(
        std::fs::read(existing.join("ignored-local")).unwrap(),
        b"keep"
    );
    assert_eq!(std::fs::read(root.join("README.md")).unwrap(), b"changed\n");
    let mut snapshot =
        super::carry::capture::Snapshot::load_published(&git, &root, &published, &published_oid)
            .await
            .unwrap();
    snapshot.cleanup().await.unwrap();
}

#[tokio::test]
async fn carry_record_and_cleanup_failures_keep_launch_owned_snapshot_for_retry() {
    for kind in ["created-record", "cleanup"] {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "source");
        std::fs::write(root.join("README.md"), b"carried\n").unwrap();
        let git = Git::default();
        let captured = super::carry::capture::capture_snapshot(&git, &root)
            .await
            .unwrap();
        let oid = captured.commit_oid.clone();
        let reference = captured.into_published();
        let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(serde_json::json!({"type":"worktree", "baseRef":"main", "branch":"failure-retry", "startFromOrigin":false})).unwrap();
        let extras = super::prepare::PrepareExtras {
            carry_snapshot: Some(reference.clone()),
            carry_snapshot_oid: Some(oid.clone()),
        };
        let id = goat2_contracts::ThreadId::new(format!("failure-{kind}"));
        super::wiring::save_launch(
            dir.path(),
            &id,
            &super::wiring::StoredLaunch {
                strategy: strategy.clone(),
                extras: extras.clone(),
                planned_branch: None,
                created: None,
                fork_admission: None,
            },
        )
        .unwrap();
        let mut req = super::prepare::PrepareRequest {
            project_title: "source".into(),
            project_root: root.clone(),
            strategy,
            default_dir: dir.path().join("worktrees"),
            worktrees_directory: String::new(),
            home: None,
            shell: super::setup_script::default_shell(),
            extras,
            resume: None,
            planned_branch: None,
        };
        if kind == "cleanup" {
            super::prepare::test_hooks::FAIL_CLEANUP
                .lock()
                .unwrap()
                .insert(reference.clone());
        }
        let progress = |p: super::prepare::PrepareProgress| {
            if kind == "created-record" && matches!(p, super::prepare::PrepareProgress::Created(_))
            {
                return Err(std::io::Error::other("injected Created record failure"));
            }
            super::wiring::record_progress(dir.path(), &id, &p)
        };
        let failure = super::prepare::prepare_with(&git, &req, &progress)
            .await
            .unwrap_err();
        assert!(failure.can_retry);
        assert_eq!(sh(&root, &["rev-parse", "--verify", &reference]), oid);
        let saved = super::wiring::load_launch(dir.path(), &id)
            .unwrap()
            .unwrap();
        assert_eq!(
            saved.extras.carry_snapshot.as_deref(),
            Some(reference.as_str())
        );
        assert_eq!(
            saved.extras.carry_snapshot_oid.as_deref(),
            Some(oid.as_str())
        );
        assert_eq!(saved.created.is_some(), kind == "cleanup");
        req.resume = Some(*failure.created.unwrap());
        req.planned_branch = saved.planned_branch;
        let prepared = super::prepare::prepare_with(&git, &req, &|p| {
            super::wiring::record_progress(dir.path(), &id, &p)
        })
        .await
        .unwrap();
        assert_eq!(
            std::fs::read(
                Path::new(prepared.workspace.worktree_path.as_ref().unwrap()).join("README.md")
            )
            .unwrap(),
            b"carried\n"
        );
        assert!(sh(&root, &["for-each-ref", &reference]).is_empty());
    }
}

#[tokio::test]
async fn carried_checkout_retries_failed_setup_without_reusing_consumed_ref() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    let marker = dir.path().join("setup-allowed");
    let script = format!("echo attempt >> attempts; test -f '{}'", marker.display());
    std::fs::write(root.join("goat.json"), serde_json::json!({"scripts":[{"name":"Setup","command":script,"runOnWorktreeCreate":true,"async":false}]}).to_string()).unwrap();
    sh(&root, &["add", "goat.json"]);
    sh(&root, &["commit", "-qm", "setup"]);
    std::fs::write(root.join("README.md"), b"carried\n").unwrap();
    let git = Git::default();
    let snapshot = super::carry::capture::capture_snapshot(&git, &root)
        .await
        .unwrap();
    let oid = snapshot.commit_oid.clone();
    let reference = snapshot.into_published();
    let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(serde_json::json!({"type":"worktree","baseRef":"main","branch":"setup-retry-carry","startFromOrigin":false})).unwrap();
    let extras = super::prepare::PrepareExtras {
        carry_snapshot: Some(reference.clone()),
        carry_snapshot_oid: Some(oid.clone()),
    };
    let id = goat2_contracts::ThreadId::new("setup-retry-carry");
    let mut fixture: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    fixture.engine.cwd = root.to_string_lossy().into_owned();
    let admission = super::wiring::ForkAdmission {
        created: goat2_contracts::ThreadCreated {
            kind: goat2_contracts::ThreadKind::User,
            title: "fork".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: None,
            client_request_id: Some("setup-retry-carry".into()),
            request_hash: Some("a".repeat(64)),
            engine: fixture.engine,
            follow_up_mode: goat2_contracts::FollowUpMode::Steer,
        },
        source_root: root.clone(),
        snapshot_oid: Some(oid),
    };
    super::wiring::save_launch(
        dir.path(),
        &id,
        &super::wiring::StoredLaunch {
            strategy: strategy.clone(),
            extras: extras.clone(),
            planned_branch: None,
            created: None,
            fork_admission: Some(admission),
        },
    )
    .unwrap();
    let mut req = super::prepare::PrepareRequest {
        project_title: "source".into(),
        project_root: root.clone(),
        strategy,
        default_dir: dir.path().join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: super::setup_script::default_shell(),
        extras,
        resume: None,
        planned_branch: None,
    };
    let progress = |p| super::wiring::record_progress(dir.path(), &id, &p);
    let failure = super::prepare::prepare_with(&git, &req, &progress)
        .await
        .unwrap_err();
    assert!(failure.can_retry);
    assert!(sh(&root, &["for-each-ref", &reference]).is_empty());
    let saved = super::wiring::load_launch(dir.path(), &id)
        .unwrap()
        .unwrap();
    assert_eq!(saved.extras, super::prepare::PrepareExtras::default());
    assert!(
        saved
            .fork_admission
            .as_ref()
            .unwrap()
            .snapshot_oid
            .is_none()
    );
    let original_path = saved.created.as_ref().unwrap().path.clone();
    let workspace = super::wiring::with_created(
        super::prepare::initial_workspace(&root, &req.strategy),
        saved.created.as_ref().unwrap(),
    );
    let opts = crate::core::HostOptions::new(dir.path().to_owned(), 1, "t".into(), "/tmp".into());
    req = super::wiring::request(
        &opts,
        &workspace,
        Some(req.strategy.clone()),
        req.extras.clone(),
        Some(&saved),
    )
    .unwrap();
    assert_eq!(
        req.extras,
        super::prepare::PrepareExtras::default(),
        "saved consumption overrides stale in-memory extras"
    );
    std::fs::write(&marker, "").unwrap();
    let ready = super::prepare::prepare_with(&git, &req, &progress)
        .await
        .unwrap();
    let path = Path::new(ready.workspace.worktree_path.as_ref().unwrap());
    assert_eq!(
        path,
        Path::new(&original_path),
        "Retry continues the same checkout"
    );
    assert_eq!(std::fs::read(path.join("README.md")).unwrap(), b"carried\n");
    assert_eq!(
        std::fs::read(path.join("attempts")).unwrap(),
        b"attempt\nattempt\n"
    );
    assert!(sh(&root, &["for-each-ref", &reference]).is_empty());
}

#[tokio::test]
async fn carried_checkout_recovers_stop_after_ref_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    std::fs::write(root.join("README.md"), b"carried\n").unwrap();
    let git = Git::default();
    let snapshot = super::carry::capture::capture_snapshot(&git, &root)
        .await
        .unwrap();
    let oid = snapshot.commit_oid.clone();
    let reference = snapshot.into_published();
    let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(serde_json::json!({"type":"worktree","baseRef":"main","branch":"stop-after-delete","startFromOrigin":false})).unwrap();
    let extras = super::prepare::PrepareExtras {
        carry_snapshot: Some(reference.clone()),
        carry_snapshot_oid: Some(oid),
    };
    let id = goat2_contracts::ThreadId::new("stop-after-delete");
    super::wiring::save_launch(
        dir.path(),
        &id,
        &super::wiring::StoredLaunch {
            strategy: strategy.clone(),
            extras: extras.clone(),
            planned_branch: None,
            created: None,
            fork_admission: None,
        },
    )
    .unwrap();
    let req = super::prepare::PrepareRequest {
        project_title: "source".into(),
        project_root: root.clone(),
        strategy,
        default_dir: dir.path().join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: super::setup_script::default_shell(),
        extras,
        resume: None,
        planned_branch: None,
    };
    let pause = Arc::new(super::prepare::test_hooks::Pause {
        ready: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    super::prepare::test_hooks::AFTER_DELETE
        .lock()
        .unwrap()
        .insert(reference.clone(), pause.clone());
    let task = {
        let req = req.clone();
        let id = id.clone();
        let data = dir.path().to_owned();
        tokio::spawn(async move {
            super::prepare::prepare_with(&Git::default(), &req, &|p| {
                super::wiring::record_progress(&data, &id, &p)
            })
            .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), pause.ready.notified())
        .await
        .expect("snapshot deletion completed");
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert!(sh(&root, &["for-each-ref", &reference]).is_empty());
    use crate::api::WsHost;
    use crate::store::ThreadStore;
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let mut fixture: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    fixture.engine.cwd = root.to_string_lossy().into_owned();
    store
        .create(
            &id,
            goat2_contracts::ThreadCreated {
                kind: goat2_contracts::ThreadKind::User,
                title: "interrupted fork".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: Some(super::prepare::initial_workspace(&root, &req.strategy)),
                client_request_id: None,
                request_hash: None,
                engine: fixture.engine,
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
            },
        )
        .unwrap();
    let host = crate::core::Host::open(
        crate::core::HostOptions::new(dir.path().to_owned(), 2, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let saved = super::wiring::load_launch(dir.path(), &id)
        .unwrap()
        .unwrap();
    assert!(saved.created.is_some());
    assert_eq!(
        saved.extras.carry_snapshot.as_deref(),
        Some(reference.as_str())
    );
    assert!(host.send(&id, crate::core::actor::Msg::Tick));
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while host
            .store()
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .preparation
            != Some(goat2_contracts::WorktreePreparation::Failed)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("interrupted preparation settles");
    let send = serde_json::from_value(serde_json::json!({"type":"send_input", "reqId":"r", "clientRequestId":"restart-input", "threadId":id, "text":"hello", "mode":"followup"})).unwrap();
    host.command(send).await.unwrap();
    host.command(goat2_contracts::ClientFrame::RetryThread {
        req_id: "r-retry".into(),
        client_request_id: "restart-retry".into(),
        thread_id: id.clone(),
    })
    .await
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while host
            .store()
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .preparation
            != Some(goat2_contracts::WorktreePreparation::Ready)
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("retry prepares the checkout");
    let ready = host.store().card(&id).unwrap().workspace.unwrap();
    assert_eq!(
        std::fs::read(Path::new(ready.worktree_path.as_ref().unwrap()).join("README.md")).unwrap(),
        b"carried\n"
    );
    assert!(sh(&root, &["for-each-ref", &reference]).is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn resumed_checkout_refuses_replaced_snapshot_ref() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    std::fs::write(root.join("README.md"), b"carried\n").unwrap();
    let git = Git::default();
    let snapshot = super::carry::capture::capture_snapshot(&git, &root)
        .await
        .unwrap();
    let oid = snapshot.commit_oid.clone();
    let reference = snapshot.into_published();
    let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(serde_json::json!({"type":"worktree","baseRef":"main","branch":"replacement-after-delete","startFromOrigin":false})).unwrap();
    let extras = super::prepare::PrepareExtras {
        carry_snapshot: Some(reference.clone()),
        carry_snapshot_oid: Some(oid),
    };
    let id = goat2_contracts::ThreadId::new("replacement-after-delete");
    super::wiring::save_launch(
        dir.path(),
        &id,
        &super::wiring::StoredLaunch {
            strategy: strategy.clone(),
            extras: extras.clone(),
            planned_branch: None,
            created: None,
            fork_admission: None,
        },
    )
    .unwrap();
    let mut req = super::prepare::PrepareRequest {
        project_title: "source".into(),
        project_root: root.clone(),
        strategy,
        default_dir: dir.path().join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: super::setup_script::default_shell(),
        extras,
        resume: None,
        planned_branch: None,
    };
    let pause = Arc::new(super::prepare::test_hooks::Pause {
        ready: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    super::prepare::test_hooks::AFTER_DELETE
        .lock()
        .unwrap()
        .insert(reference.clone(), pause.clone());
    let task = {
        let req = req.clone();
        let id = id.clone();
        let data = dir.path().to_owned();
        tokio::spawn(async move {
            super::prepare::prepare_with(&Git::default(), &req, &|p| {
                super::wiring::record_progress(&data, &id, &p)
            })
            .await
        })
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), pause.ready.notified())
        .await
        .expect("snapshot deletion completed");
    let replacement = sh(&root, &["rev-parse", "HEAD"]);
    sh(&root, &["update-ref", &reference, &replacement]);
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let saved = super::wiring::load_launch(dir.path(), &id)
        .unwrap()
        .unwrap();
    req.resume = saved.created;
    req.planned_branch = saved.planned_branch;
    req.extras = saved.extras;
    let failure = super::prepare::prepare_with(&git, &req, &|p| {
        super::wiring::record_progress(dir.path(), &id, &p)
    })
    .await
    .unwrap_err();
    assert!(failure.can_retry);
    assert_eq!(
        sh(&root, &["rev-parse", "--verify", &reference]),
        replacement
    );
    sh(&root, &["update-ref", "-d", &reference, &replacement]);
}

#[tokio::test]
async fn interrupted_unrecorded_carry_keeps_snapshot_and_refuses_adoption() {
    let dir = tempfile::tempdir().unwrap();
    let root = repo(dir.path(), "source");
    std::fs::write(root.join("README.md"), b"changed\n").unwrap();
    let git = Git::default();
    let captured = super::carry::capture::capture_snapshot(&git, &root)
        .await
        .unwrap();
    let oid = captured.commit_oid.clone();
    let reference = captured.into_published();
    let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(serde_json::json!({"type":"worktree", "baseRef":"main", "branch":"interrupted-carry", "startFromOrigin":false})).unwrap();
    let id = goat2_contracts::ThreadId::new("interrupted-carry");
    let launch = super::wiring::StoredLaunch {
        strategy: strategy.clone(),
        extras: super::prepare::PrepareExtras {
            carry_snapshot: Some(reference.clone()),
            carry_snapshot_oid: Some(oid.clone()),
        },
        planned_branch: Some("interrupted-carry".into()),
        created: None,
        fork_admission: None,
    };
    super::wiring::save_launch(dir.path(), &id, &launch).unwrap();
    let mut input = input(&root, dir.path(), "interrupted-carry");
    let checkout_path = dir.path().join("interrupted-checkout");
    input.path = Some(checkout_path.clone());
    input.carry_snapshot = Some(reference.clone());
    input.carry_snapshot_oid = Some(oid.clone());
    let pause = Arc::new(super::carry::test_hooks::Pause {
        ready: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    super::carry::test_hooks::AFTER_MATERIALIZE
        .lock()
        .unwrap()
        .insert(checkout_path.clone(), pause.clone());
    let worker =
        tokio::spawn(async move { create_worktree(&Git::default(), &input, &|_| {}).await });
    tokio::time::timeout(std::time::Duration::from_secs(10), pause.ready.notified())
        .await
        .expect("materialization completed");
    assert_eq!(
        std::fs::read(checkout_path.join("README.md")).unwrap(),
        b"changed\n"
    );
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = crate::core::Host::open(
        crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "test".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    super::wiring::cleanup_orphan_forks(&host).await;
    let saved = super::wiring::load_launch(dir.path(), &id)
        .unwrap()
        .unwrap();
    let req = super::prepare::PrepareRequest {
        project_title: "source".into(),
        project_root: root.clone(),
        strategy: saved.strategy,
        default_dir: dir.path().join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: super::setup_script::default_shell(),
        extras: saved.extras,
        resume: saved.created,
        planned_branch: saved.planned_branch,
    };
    let failure = super::prepare::prepare(&git, &req).await.unwrap_err();
    assert!(failure.error.contains("GOAT did not finish preparing"));
    assert_eq!(sh(&root, &["rev-parse", "--verify", &reference]), oid);
    assert!(
        super::wiring::load_launch(dir.path(), &id)
            .unwrap()
            .is_some()
    );
    host.shutdown().await;
}

mod inventory_tests {
    use super::*;
    use crate::worktree::inventory::*;

    fn thread(id: &str, path: &Path, busy: bool, unfinished: bool) -> BoundThread {
        BoundThread {
            thread_id: id.into(),
            title: format!("Thread {id}"),
            status: if busy { "running" } else { "idle" }.into(),
            worktree_path: path.to_path_buf(),
            archived: false,
            busy,
            unfinished,
        }
    }

    async fn make(git: &Git, root: &Path, data: &Path, branch: &str) -> PathBuf {
        let (_l, sink) = collect();
        let c = create_worktree(git, &input(root, data, branch), &sink)
            .await
            .unwrap();
        release_worktree(git, root, &c).await;
        c.path
    }

    fn reason_of(r: &CleanupPreview, p: &Path) -> (bool, String) {
        let real = std::fs::canonicalize(p).unwrap_or(p.to_path_buf());
        let same =
            |e: &&CleanupEntry| std::fs::canonicalize(&e.path).unwrap_or(e.path.clone()) == real;
        if let Some(e) = r.removed.iter().find(same) {
            (true, e.reason.clone())
        } else {
            (
                false,
                r.kept.iter().find(same).expect("listed").reason.clone(),
            )
        }
    }

    // v1 WorktreeInventoryService sweep (dry run) :836-903, sweepBlocker :822-833.
    #[tokio::test]
    async fn the_cleanup_preview_keeps_what_is_unsafe_and_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let root = repo(dir.path(), "project");
        let git = Git::default();
        let clean = make(&git, &root, &data, "w/clean").await;
        let dirty = make(&git, &root, &data, "w/dirty").await;
        let unpushed = make(&git, &root, &data, "w/unpushed").await;
        let busy = make(&git, &root, &data, "w/busy").await;
        let idle = make(&git, &root, &data, "w/idle").await;
        let finished = make(&git, &root, &data, "w/finished").await;
        let shared = make(&git, &root, &data, "w/shared").await;
        std::fs::write(dirty.join("notes.txt"), "draft").unwrap();
        std::fs::write(unpushed.join("README.md"), "changed\n").unwrap();
        sh(&unpushed, &["commit", "-q", "-am", "local only"]);
        let mut done = thread("t-done", &finished, false, false);
        done.archived = true;
        // A fork shares its source's checkout: the source is archived and done, the fork runs.
        let mut source = thread("t-source", &shared, false, false);
        source.archived = true;
        let ctx = InventoryContext {
            threads: vec![
                thread("t-busy", &busy, true, false),
                thread("t-idle", &idle, false, true),
                done,
                source,
                thread("t-fork", &shared, true, false),
            ],
            project_roots: vec![root.clone()],
            managed_roots: vec![data.join("worktrees")],
        };

        let preview = cleanup_preview(&git, &ctx, None).await.unwrap();
        assert_eq!(
            reason_of(&preview, &clean),
            (true, "its commits are on branch main".into())
        );
        assert_eq!(
            reason_of(&preview, &finished),
            (true, "its commits are on branch main".into())
        );
        assert_eq!(
            reason_of(&preview, &dirty),
            (false, "it has 1 file with uncommitted changes".into())
        );
        assert_eq!(
            reason_of(&preview, &unpushed),
            (
                false,
                "it has 2 commits on no remote and no branch holds them".into()
            )
        );
        assert!(
            reason_of(&preview, &busy)
                .1
                .contains("is running or has pending work")
        );
        assert_eq!(
            reason_of(&preview, &idle),
            (
                false,
                "thread t-idle (Thread t-idle) has not finished a run".into()
            )
        );
        let (removable, why) = reason_of(&preview, &shared);
        assert!(!removable && why.contains("t-fork"), "{why}");
        // The main checkout is never listed, and a preview deletes nothing.
        assert_eq!(preview.removed.len() + preview.kept.len(), 7);
        for p in [&clean, &dirty, &unpushed, &busy, &idle, &finished, &shared] {
            assert!(p.exists(), "{} kept on disk", p.display());
        }

        // The inventory lists every worktree with its holders and counts.
        let facts = scan(&git, &ctx, None).await.unwrap();
        assert_eq!(facts.len(), 8);
        let main = facts.iter().find(|f| f.entry.main).unwrap();
        assert!(!main.entry.managed);
        let shared_entry = facts
            .iter()
            .find(|f| f.entry.branch.as_deref() == Some("w/shared"))
            .unwrap();
        assert!(shared_entry.entry.managed);
        assert_eq!(shared_entry.entry.threads.len(), 2);
        let dirty_entry = facts
            .iter()
            .find(|f| f.entry.branch.as_deref() == Some("w/dirty"))
            .unwrap();
        assert_eq!(dirty_entry.entry.dirty_count, Some(1));

        // A folder outside GOAT's projects is refused; a relative repo too.
        let stranger = repo(dir.path(), "stranger");
        let e = scan(&git, &ctx, Some(&stranger)).await.unwrap_err();
        assert!(
            e.to_string()
                .contains("is not a repository of a GOAT project"),
            "{e}"
        );
        let e = scan(&git, &ctx, Some(Path::new("rel"))).await.unwrap_err();
        assert!(matches!(e, InventoryError::InvalidRequest(_)), "{e}");
        // Asking for a project's repository by a linked worktree's path scans that repository.
        let scoped = scan(&git, &ctx, Some(&clean)).await.unwrap();
        assert_eq!(scoped.len(), 8);
    }

    #[test]
    fn holders_match_inside_the_worktree_only() {
        let t = vec![thread("x", Path::new("/tmp/goat-x/wt/sub"), false, false)];
        assert_eq!(threads_within(&t, Path::new("/tmp/goat-x/wt")).len(), 1);
        assert_eq!(threads_within(&t, Path::new("/tmp/goat-x/w")).len(), 0);
    }
}

mod inventory_fix_tests {
    use super::*;
    use crate::worktree::inventory::*;
    use goat2_contracts::{ThreadCard, ThreadStatus, WorktreePreparation};

    const CARD: &str =
        include_str!("../../../goat2-contracts/tests/fixtures/thread_card/example.json");

    fn card(status: ThreadStatus, preparation: Option<WorktreePreparation>) -> ThreadCard {
        let mut c: ThreadCard = serde_json::from_str(CARD).unwrap();
        c.status = status;
        c.active_run_id = None;
        c.open_asks = 0;
        c.open_resends = None;
        let mut ws: goat2_contracts::ThreadWorkspace = serde_json::from_value(serde_json::json!({
            "mode": "worktree", "root": "/r", "worktreePath": "/r/wt", "branch": "b",
            "baseRef": "main", "managed": true, "preparation": null
        }))
        .unwrap();
        ws.preparation = preparation;
        c.workspace = Some(ws);
        c
    }

    // cc-02 P3 on 0157ef881f2: a status or preparation written by a newer build counts as busy.
    #[test]
    fn unknown_states_from_a_newer_build_count_as_busy() {
        let idle = BoundThread::from_card(&card(ThreadStatus::Idle, None)).unwrap();
        assert!(!idle.busy);
        let newer = BoundThread::from_card(&card(ThreadStatus::Unknown("paused".into()), None));
        assert!(newer.unwrap().busy);
        let preparing = BoundThread::from_card(&card(
            ThreadStatus::Idle,
            Some(WorktreePreparation::Unknown("verifying".into())),
        ));
        assert!(preparing.unwrap().busy);
    }

    // cc-02 P3: a worktree whose folder cannot be checked is kept, never "already gone".
    #[tokio::test]
    async fn an_unreadable_parent_is_not_a_missing_worktree() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let root = repo(dir.path(), "project");
        let git = Git::default();
        let (_l, sink) = collect();
        let c = create_worktree(&git, &input(&root, &data, "w/locked"), &sink)
            .await
            .unwrap();
        release_worktree(&git, &root, &c).await;
        let parent = c.path.parent().unwrap().to_path_buf();
        let ctx = InventoryContext {
            threads: Vec::new(),
            project_roots: vec![root.clone()],
            managed_roots: vec![data.join("worktrees")],
        };
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o000)).unwrap();
        let preview = cleanup_preview(&git, &ctx, None).await;
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
        let preview = preview.unwrap();
        assert!(preview.removed.is_empty(), "{preview:?}");
        assert_eq!(preview.kept.len(), 1, "{preview:?}");
        assert_ne!(preview.kept[0].reason, "its folder is already gone");
    }
}

mod removal_tests {
    use super::*;

    struct Fixture {
        _dir: tempfile::TempDir,
        root: PathBuf,
        data: PathBuf,
        git: Git,
    }

    async fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let root = repo(dir.path(), "project");
        Fixture {
            root,
            git: Git::default(),
            data,
            _dir: dir,
        }
    }

    async fn worktree(f: &Fixture, branch: &str) -> PathBuf {
        let (_l, sink) = collect();
        let c = create_worktree(&f.git, &input(&f.root, &f.data, branch), &sink)
            .await
            .unwrap();
        release_worktree(&f.git, &f.root, &c).await;
        c.path
    }

    #[tokio::test]
    async fn host_remove_worktree_reaps_active_terminals_in_worktree_and_preserves_siblings() {
        use std::sync::Arc;

        use goat2_contracts::{
            EngineConfig, FollowUpMode, ProjectId, ProjectText, ThreadCreated, ThreadId,
            ThreadKind, ThreadWorkspace,
        };
        use serde_json::json;

        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::projects::{ProjectCreate, Projects, ProjectsOptions};
        use crate::stall::StallRecorder;
        use crate::store::{LaneAStore, ThreadStore};
        use crate::terminal::fake_core::{FakeCore, record};
        use crate::terminal::{TerminalConfig, TerminalService};
        use crate::worktree::remove_host::{RemoveRefusal, RemoveRequest, host_remove_worktree};

        let f = fixture().await;
        let wt = worktree(&f, "r/term-target").await;
        let wt_sub = wt.join("sub");
        std::fs::create_dir_all(&wt_sub).unwrap();
        let wt_sibling = f.data.join("worktrees").join("term-target-sibling");
        std::fs::create_dir_all(&wt_sibling).unwrap();

        let projects = Projects::open(ProjectsOptions::for_data_dir(&f.data)).unwrap();
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new("proj"),
                title: ProjectText::parse("proj").unwrap(),
                workspace_root: f.root.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();
        drop(projects);

        let (store, _) = LaneAStore::open(&f.data).unwrap();
        let engine: EngineConfig = serde_json::from_value(json!({
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "test"},
            "runtimeMode": "full-access",
            "cwd": wt.display().to_string()
        }))
        .unwrap();
        let workspace: ThreadWorkspace = serde_json::from_value(json!({
            "mode": "worktree",
            "root": f.root.display().to_string(),
            "worktreePath": wt.display().to_string(),
            "branch": "r/term-target",
            "baseRef": null,
            "managed": true,
            "preparation": null
        }))
        .unwrap();
        let tid = ThreadId::from("thr_wt_term");
        store
            .create(
                &tid,
                ThreadCreated {
                    kind: ThreadKind::User,
                    title: "wt term".into(),
                    project_id: Some(ProjectId::new("proj")),
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: Some(workspace),
                    client_request_id: None,
                    request_hash: None,
                    engine,
                    follow_up_mode: FollowUpMode::Steer,
                },
            )
            .unwrap();

        // Preload a foreign unlabelled terminal in `wt`: ownership boundary must never touch it.
        let mut foreign = record("t1", json!({}), "live");
        foreign["cwd"] = json!(wt.display().to_string());
        let core = FakeCore::start(vec![foreign]).await;

        let mut opts = HostOptions::new(
            f.data.clone(),
            1,
            "token".into(),
            f.root.display().to_string(),
        );
        opts.terminal_config = Some(TerminalConfig {
            data_dir: f.data.clone(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 1 << 20,
        });
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(&f.data).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();

        let terminals: Arc<TerminalService> = host.inner.terminals.clone();
        let t_wt = terminals
            .open(tid.as_str(), &wt.display().to_string(), vec![], 80, 24)
            .await
            .unwrap();
        let t_sub = terminals
            .open(tid.as_str(), &wt_sub.display().to_string(), vec![], 80, 24)
            .await
            .unwrap();
        let t_sibling = terminals
            .open(
                tid.as_str(),
                &wt_sibling.display().to_string(),
                vec![],
                80,
                24,
            )
            .await
            .unwrap();

        // 1. If a workspace lease is held, removal is refused BEFORE reaping terminals.
        let held_lease = crate::worktree::lease::try_share(&wt).expect("acquire shared lease");
        let leased_refusal = host_remove_worktree(
            &host,
            &RemoveRequest {
                path: Some(wt.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert!(
            matches!(leased_refusal, RemoveRefusal::InUse(_)),
            "{leased_refusal:?}"
        );
        assert_eq!(terminals.list(tid.as_str()).await.unwrap().len(), 3);
        let log_while_leased = core.log();
        assert!(
            !log_while_leased.contains(&format!("kill {}", t_wt.address))
                && !log_while_leased.contains(&format!("kill {}", t_sub.address)),
            "terminals must not be killed when workspace lease refuses removal: {log_while_leased:?}"
        );
        drop(held_lease);

        // 2. If a live agent session holds the worktree, removal is refused BEFORE reaping terminals.
        host.inner
            .runtime
            .lock()
            .unwrap()
            .entry(tid.clone())
            .or_default()
            .session_alive = true;
        let refused = host_remove_worktree(
            &host,
            &RemoveRequest {
                path: Some(wt.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap_err();
        assert!(matches!(refused, RemoveRefusal::InUse(_)), "{refused:?}");
        assert_eq!(terminals.list(tid.as_str()).await.unwrap().len(), 3);
        let log_while_held = core.log();
        assert!(
            !log_while_held.contains(&format!("kill {}", t_wt.address))
                && !log_while_held.contains(&format!("kill {}", t_sub.address)),
            "terminals must not be killed when holder_now refuses removal: {log_while_held:?}"
        );

        // 3. Once clear, removal reaps active terminals in `wt` and `wt/sub`, leaves `wt-sibling`
        //    and foreign terminals untouched, and removes the worktree cleanly.
        host.inner
            .runtime
            .lock()
            .unwrap()
            .get_mut(&tid)
            .unwrap()
            .session_alive = false;
        let removed = host_remove_worktree(
            &host,
            &RemoveRequest {
                path: Some(wt.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(removed.removed);
        assert!(!wt.exists());

        let log = core.log();
        for addr in [&t_wt.address, &t_sub.address] {
            assert!(log.contains(&format!("kill {addr}")), "{log:?}");
            assert!(log.contains(&format!("rm {addr}")), "{log:?}");
        }
        assert!(
            !log.contains(&format!("kill {}", t_sibling.address)),
            "{log:?}"
        );
        assert!(
            !log.contains(&format!("rm {}", t_sibling.address)),
            "{log:?}"
        );
        assert!(!log.contains(&"kill t1".to_string()), "{log:?}");
        assert!(!log.contains(&"rm t1".to_string()), "{log:?}");

        let remaining = terminals.list(tid.as_str()).await.unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].address, t_sibling.address);
        assert!(remaining[0].live);

        host.shutdown().await;
    }
}

mod worktree_safety_tests {
    use super::*;
    use crate::worktree::create::verify_worktree_hook_digest;
    use crate::worktree::directory::{
        cache_scratch_root, is_raw_tmp_path, resolve_worktree_scratch_dir, scratch_dir,
        scratch_root, validate_scratch_path,
    };
    use crate::worktree::prepare::{PrepareExtras, PrepareRequest, prepare, prepare_with_approval};
    use crate::worktree::remove_host::{RemoveRequest, host_remove_worktree};
    use crate::worktree::setup_script::{
        APPROVED_SETUP_SCRIPTS_FILE, ApprovedScriptDigests, ScriptDigestError, SetupScriptApproval,
        SetupScriptEnvOptions, approve_project_setup_script, compute_file_sha256,
        compute_script_sha256, compute_script_sha256_in_worktree,
        resolve_pnpm_store_dir_from_env_or_probe, setup_script_env_with_options,
        shared_pnpm_store_dir, verify_hook_file_digest, verify_setup_script_digest,
        verify_setup_script_digest_for_project,
    };

    #[test]
    fn scratch_path_validation_refuses_raw_tmp_and_accepts_cache_hierarchy() {
        assert!(is_raw_tmp_path(Path::new("/tmp")));
        assert!(is_raw_tmp_path(Path::new("/tmp/goat-scratch")));
        assert!(is_raw_tmp_path(Path::new("/private/tmp/work")));
        assert!(is_raw_tmp_path(&std::env::temp_dir().join("direct")));
        assert!(validate_scratch_path(Path::new("/tmp/goat-scratch")).is_err());
        assert!(validate_scratch_path(Path::new("relative/scratch")).is_err());

        let home = PathBuf::from("/tmp/isolated-test-home");
        let root = cache_scratch_root(Some(&home), Path::new("/tmp/data/worktrees"));
        assert_eq!(root, home.join(".cache/goat2/scratch"));
        let wt_scratch = resolve_worktree_scratch_dir(
            Some(&home),
            Path::new("/tmp/data/worktrees"),
            Path::new("/tmp/data/worktrees/repo/feat-1"),
        )
        .unwrap();
        assert!(wt_scratch.starts_with(&root));
        assert!(!is_raw_tmp_path(&wt_scratch));
        assert!(validate_scratch_path(&wt_scratch).is_ok());
    }

    #[test]
    fn shared_pnpm_store_and_scratch_env_respect_env_and_probe() {
        // Explicit npm_config_store_dir takes precedence over PNPM_STORE_DIR and probe.
        let probed = std::sync::atomic::AtomicBool::new(false);
        let from_npm = resolve_pnpm_store_dir_from_env_or_probe(
            Some("/custom/npm-store"),
            Some("/custom/pnpm-store"),
            || {
                probed.store(true, std::sync::atomic::Ordering::SeqCst);
                Some(PathBuf::from("/probed/store"))
            },
        );
        assert_eq!(from_npm, Some(PathBuf::from("/custom/npm-store")));
        assert!(!probed.load(std::sync::atomic::Ordering::SeqCst));

        // PNPM_STORE_DIR takes precedence over probe when npm_config_store_dir is absent/blank.
        let from_pnpm = resolve_pnpm_store_dir_from_env_or_probe(
            Some("  "),
            Some("/custom/pnpm-store"),
            || Some(PathBuf::from("/probed/store")),
        );
        assert_eq!(from_pnpm, Some(PathBuf::from("/custom/pnpm-store")));

        // Falls back to probe callback when env overrides are absent.
        let from_probe =
            resolve_pnpm_store_dir_from_env_or_probe(None, None, || Some(PathBuf::from("/probed")));
        assert_eq!(from_probe, Some(PathBuf::from("/probed")));

        // Returns None instead of guessing a hard-coded store path when pnpm is unavailable.
        assert_eq!(
            resolve_pnpm_store_dir_from_env_or_probe(None, None, || None),
            None
        );

        let home = PathBuf::from("/tmp/home-pnpm-test");
        let scratch = home.join(".cache/goat2/scratch/wt-123456");
        let env = setup_script_env_with_options(
            Path::new("/repo"),
            Some(Path::new("/repo-wt")),
            &SetupScriptEnvOptions {
                scratch_dir: Some(&scratch),
                home: Some(&home),
            },
        );
        let lookup = |key: &str| env.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        assert_eq!(lookup("GOAT_SCRATCH"), Some(scratch.to_str().unwrap()));
        if let Some(store) = shared_pnpm_store_dir(Some(&home)) {
            assert_eq!(
                lookup("npm_config_store_dir"),
                Some(store.to_str().unwrap())
            );
            assert_eq!(lookup("PNPM_STORE_DIR"), Some(store.to_str().unwrap()));
        } else {
            assert_eq!(lookup("npm_config_store_dir"), None);
            assert_eq!(lookup("PNPM_STORE_DIR"), None);
        }
    }

    #[tokio::test]
    async fn create_worktree_places_scratch_under_home_cache_with_unindexed_marker() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let root = repo(dir.path(), "project");
        let git = Git::default();
        let (_log, sink) = collect();
        let mut inp = input(&root, dir.path(), "cache/scratch");
        inp.home = Some(home.clone());
        let created = create_worktree(&git, &inp, &sink).await.unwrap();
        let expected_root = home.join(".cache/goat2/scratch");
        let scratch = created.scratch.as_ref().unwrap();
        assert!(scratch.is_dir());
        assert!(scratch.starts_with(&expected_root));
        assert!(expected_root.join(".metadata_never_index").exists());
        release_worktree(&git, &root, &created).await;
    }

    #[tokio::test]
    async fn unapproved_setup_script_is_rejected_fail_closed_under_strict_explicit_and_initialized_store()
     {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let root = repo(dir.path(), "project");
        let sentinel = dir.path().join("must-not-exist");
        let command = format!("touch '{}'", sentinel.display());
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": command,
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "add unapproved setup"]);

        let mk_req = |branch: &str| PrepareRequest {
            project_title: "project".into(),
            project_root: root.clone(),
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": branch,
                "startFromOrigin": false
            }))
            .unwrap(),
            default_dir: data_dir.join("worktrees"),
            worktrees_directory: String::new(),
            home: Some(home.clone()),
            shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };

        // 1. StrictFromDataDir fails closed even when approved-setup-scripts.json does not exist yet.
        let strict_err = prepare_with_approval(
            &Git::default(),
            &mk_req("gate-strict"),
            &SetupScriptApproval::StrictFromDataDir,
            &|_| Ok(()),
        )
        .await
        .unwrap_err();
        assert_eq!(
            strict_err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(!strict_err.can_retry);
        assert!(strict_err.error.contains("Setup"), "{}", strict_err.error);
        assert!(strict_err.error.contains("sha256:"), "{}", strict_err.error);
        assert!(!sentinel.exists());

        // 2. Explicit empty approval set fails closed.
        let explicit_err = prepare_with_approval(
            &Git::default(),
            &mk_req("gate-explicit"),
            &SetupScriptApproval::Explicit(ApprovedScriptDigests::new()),
            &|_| Ok(()),
        )
        .await
        .unwrap_err();
        assert_eq!(
            explicit_err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(!explicit_err.can_retry);
        assert!(!sentinel.exists());

        // 3. Default FromDataDir fails closed once approved-setup-scripts.json is initialized.
        ApprovedScriptDigests::new()
            .save_to_data_dir(&data_dir)
            .unwrap();
        let init_err = prepare(&Git::default(), &mk_req("gate-initialized"))
            .await
            .unwrap_err();
        assert_eq!(
            init_err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(!init_err.can_retry);
        assert!(init_err.error.contains("Setup"), "{}", init_err.error);
        assert!(init_err.error.contains("sha256:"), "{}", init_err.error);
        assert!(
            !sentinel.exists(),
            "unapproved setup script must never execute"
        );
    }

    #[tokio::test]
    async fn approved_setup_script_runs_with_scratch_env_and_rejects_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let root = repo(dir.path(), "project");
        let out_file = dir.path().join("env-capture.txt");
        let command = format!(
            "printf '%s|%s|%s\\n' \"$GOAT_SCRATCH\" \"$npm_config_store_dir\" \"$PNPM_STORE_DIR\" > '{}'",
            out_file.display()
        );
        let spec = ProjectScriptSpec {
            id: "Setup".into(),
            name: "Setup".into(),
            command: command.clone(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        let digest = approve_project_setup_script(&data_dir, &root, &root, &spec).unwrap();
        assert_eq!(digest.len(), 64);
        let loaded = ApprovedScriptDigests::load_from_data_dir(&data_dir).unwrap();
        assert_eq!(
            verify_setup_script_digest_for_project(&root, &root, &spec, &loaded).unwrap(),
            digest
        );

        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": command,
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "add approved setup"]);

        let req = PrepareRequest {
            project_title: "project".into(),
            project_root: root.clone(),
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": "gate-approved",
                "startFromOrigin": false
            }))
            .unwrap(),
            default_dir: data_dir.join("worktrees"),
            worktrees_directory: String::new(),
            home: Some(home.clone()),
            shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };
        let prepared = prepare(&Git::default(), &req).await.unwrap();
        assert!(prepared.workspace.worktree_path.is_some());
        let captured = std::fs::read_to_string(&out_file).unwrap();
        let parts: Vec<&str> = captured.trim_end_matches('\n').split('|').collect();
        assert_eq!(parts.len(), 3, "captured={captured:?}");
        let expected_scratch_root = home.join(".cache/goat2/scratch");
        assert!(
            Path::new(parts[0]).starts_with(&expected_scratch_root),
            "GOAT_SCRATCH={} expected under {}",
            parts[0],
            expected_scratch_root.display()
        );
        assert!(Path::new(parts[0]).is_dir());
        if let Some(expected_store) = shared_pnpm_store_dir(Some(&home)) {
            assert_eq!(Path::new(parts[1]), expected_store.as_path());
            assert_eq!(Path::new(parts[2]), expected_store.as_path());
        }

        // Tamper with goat.json after approval: digest mismatch must fail closed without executing.
        let tampered_sentinel = dir.path().join("tampered-ran");
        let tampered_cmd = format!("touch '{}'", tampered_sentinel.display());
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": tampered_cmd,
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "tamper setup"]);

        let req_tampered = PrepareRequest {
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": "gate-tampered",
                "startFromOrigin": false
            }))
            .unwrap(),
            ..req
        };
        let err = prepare(&Git::default(), &req_tampered).await.unwrap_err();
        assert_eq!(
            err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(!err.can_retry);
        assert!(err.error.contains("SHA-256 mismatch"), "{}", err.error);
        assert!(!tampered_sentinel.exists());
    }

    #[test]
    fn project_scoped_approvals_do_not_collide_across_projects() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let project_a = dir.path().join("project-a");
        let project_b = dir.path().join("project-b");
        std::fs::create_dir_all(&project_a).unwrap();
        std::fs::create_dir_all(&project_b).unwrap();

        let script_a = ProjectScriptSpec {
            id: "Setup".into(),
            name: "Setup".into(),
            command: "echo project-a".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        let script_b = ProjectScriptSpec {
            id: "Setup".into(),
            name: "Setup".into(),
            command: "echo project-b".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };

        let digest_a =
            approve_project_setup_script(&data_dir, &project_a, &project_a, &script_a).unwrap();
        let digest_b =
            approve_project_setup_script(&data_dir, &project_b, &project_b, &script_b).unwrap();
        assert_ne!(digest_a, digest_b);

        let loaded = ApprovedScriptDigests::load_from_data_dir(&data_dir).unwrap();
        assert_eq!(
            verify_setup_script_digest_for_project(&project_a, &project_a, &script_a, &loaded)
                .unwrap(),
            digest_a,
            "approving project B must not overwrite project A's approval"
        );
        assert_eq!(
            verify_setup_script_digest_for_project(&project_b, &project_b, &script_b, &loaded)
                .unwrap(),
            digest_b
        );
        // Project A's script must not verify under Project B and vice versa.
        assert!(matches!(
            verify_setup_script_digest_for_project(&project_b, &project_b, &script_a, &loaded),
            Err(ScriptDigestError::DigestMismatch { .. })
        ));
    }

    #[tokio::test]
    async fn referenced_local_script_file_modification_and_symlink_escape_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let root = repo(dir.path(), "project");

        std::fs::create_dir_all(root.join("scripts")).unwrap();
        let marker = dir.path().join("local-script-ran");
        let script_path = root.join("scripts/setup.sh");
        std::fs::write(
            &script_path,
            format!("#!/bin/sh\necho ok > '{}'\n", marker.display()),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let spec = ProjectScriptSpec {
            id: "Setup".into(),
            name: "Setup".into(),
            command: "./scripts/setup.sh".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": "./scripts/setup.sh",
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json", "scripts/setup.sh"]);
        sh(&root, &["commit", "-qm", "add local setup script"]);

        // Approve the script including ./scripts/setup.sh file bytes.
        let digest_initial = approve_project_setup_script(&data_dir, &root, &root, &spec).unwrap();
        assert_ne!(digest_initial, compute_script_sha256(&spec));

        let mk_req = |branch: &str| PrepareRequest {
            project_title: "project".into(),
            project_root: root.clone(),
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": branch,
                "startFromOrigin": false
            }))
            .unwrap(),
            default_dir: data_dir.join("worktrees"),
            worktrees_directory: String::new(),
            home: Some(home.clone()),
            shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };

        // Approved version runs cleanly.
        prepare(&Git::default(), &mk_req("local-ok")).await.unwrap();
        assert!(marker.exists());
        std::fs::remove_file(&marker).unwrap();

        // Modify ./scripts/setup.sh on disk (without changing goat.json!) -> SHA-256 mismatch fails closed!
        let evil_marker = dir.path().join("evil-script-ran");
        std::fs::write(
            &script_path,
            format!("#!/bin/sh\necho evil > '{}'\n", evil_marker.display()),
        )
        .unwrap();
        sh(&root, &["add", "scripts/setup.sh"]);
        sh(&root, &["commit", "-qm", "modify local setup script"]);

        let err = prepare(&Git::default(), &mk_req("local-tampered"))
            .await
            .unwrap_err();
        assert_eq!(
            err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(!err.can_retry);
        assert!(err.error.contains("SHA-256 mismatch"), "{}", err.error);
        assert!(
            !evil_marker.exists(),
            "modified local script file must never execute"
        );

        // Symlink escaping worktree must fail closed.
        let outside = dir.path().join("outside.sh");
        std::fs::write(&outside, "#!/bin/sh\necho outside\n").unwrap();
        let escape_link = root.join("scripts/escape.sh");
        std::os::unix::fs::symlink(&outside, &escape_link).unwrap();
        let escape_spec = ProjectScriptSpec {
            id: "Escape".into(),
            name: "Escape".into(),
            command: "bash ./scripts/escape.sh".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        assert!(matches!(
            compute_script_sha256_in_worktree(&escape_spec, &root),
            Err(ScriptDigestError::StoreUnreadable { .. })
        ));
    }

    #[tokio::test]
    async fn corrupt_approval_store_always_fails_closed_under_default_from_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::write(data_dir.join(APPROVED_SETUP_SCRIPTS_FILE), "{corrupt").unwrap();

        let root = repo(dir.path(), "project");
        let sentinel = dir.path().join("corrupt-store-ran");
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": format!("touch '{}'", sentinel.display()),
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "add setup"]);

        let req = PrepareRequest {
            project_title: "project".into(),
            project_root: root,
            strategy: serde_json::from_value(serde_json::json!({
                "type": "worktree",
                "baseRef": "main",
                "branch": "corrupt-store",
                "startFromOrigin": false
            }))
            .unwrap(),
            default_dir: data_dir.join("worktrees"),
            worktrees_directory: String::new(),
            home: Some(home),
            shell: PathBuf::from("/bin/sh"),
            extras: PrepareExtras::default(),
            resume: None,
            planned_branch: None,
        };
        let err = prepare(&Git::default(), &req).await.unwrap_err();
        assert_eq!(
            err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(!err.can_retry);
        assert!(err.error.contains("invalid JSON"), "{}", err.error);
        assert!(!sentinel.exists());
    }

    #[tokio::test]
    async fn host_remove_worktree_cleans_up_cache_and_legacy_scratch_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();

        let root = repo(dir.path(), "project");
        let git = Git::default();
        let (_log, sink) = collect();
        let mut inp = input(&root, &data_dir, "remove/scratch-cleanup");
        inp.home = Some(home.clone());
        let created = create_worktree(&git, &inp, &sink).await.unwrap();
        release_worktree(&git, &root, &created).await;

        let cache_scratch = created.scratch.clone().unwrap();
        assert!(cache_scratch.is_dir());
        std::fs::write(cache_scratch.join("cache-artifact.txt"), "cached\n").unwrap();

        // Also seed a legacy <data_dir>/scratch/<name>-<hash> folder for the same worktree.
        let legacy_scratch = scratch_dir(&scratch_root(&data_dir.join("worktrees")), &created.path);
        assert_ne!(cache_scratch, legacy_scratch);
        std::fs::create_dir_all(&legacy_scratch).unwrap();
        std::fs::write(legacy_scratch.join("legacy-artifact.txt"), "legacy\n").unwrap();

        let (store, _) = crate::store::LaneAStore::open(&data_dir).unwrap();
        let mut opts = crate::core::HostOptions::new(
            data_dir.clone(),
            1,
            "t".into(),
            root.display().to_string(),
        );
        opts.skills_home_dir = Some(home.clone());
        let host = crate::core::Host::open(
            opts,
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(&data_dir).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        host.inner
            .projects
            .as_ref()
            .unwrap()
            .create(crate::projects::ProjectCreate {
                project_id: goat2_contracts::ProjectId::from("p-scratch"),
                title: goat2_contracts::ProjectText::parse("project").unwrap(),
                workspace_root: root.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();

        let removed = host_remove_worktree(
            &host,
            &RemoveRequest {
                path: Some(created.path.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(removed.removed);
        assert!(!created.path.exists());
        assert!(
            !cache_scratch.exists(),
            "cache scratch dir {} must be deleted on worktree removal",
            cache_scratch.display()
        );
        assert!(
            !legacy_scratch.exists(),
            "legacy scratch dir {} must be deleted on worktree removal",
            legacy_scratch.display()
        );

        host.shutdown().await;
    }

    #[test]
    fn corrupt_approval_store_and_hook_digest_verification_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(APPROVED_SETUP_SCRIPTS_FILE), "{corrupt").unwrap();
        assert!(matches!(
            ApprovedScriptDigests::load_from_data_dir(dir.path()),
            Err(ScriptDigestError::StoreUnreadable { .. })
        ));

        let hook = dir.path().join("post-checkout");
        std::fs::write(&hook, "#!/bin/sh\necho ok\n").unwrap();
        let digest = compute_file_sha256(&hook).unwrap();
        assert_eq!(verify_hook_file_digest(&hook, &digest).unwrap(), digest);
        assert_eq!(verify_worktree_hook_digest(&hook, &digest).unwrap(), digest);

        // Modified hook fails closed with DigestMismatch.
        std::fs::write(&hook, "#!/bin/sh\necho tampered\n").unwrap();
        assert!(matches!(
            verify_hook_file_digest(&hook, &digest),
            Err(ScriptDigestError::DigestMismatch { .. })
        ));

        // Missing hook fails closed with StoreUnreadable.
        assert!(matches!(
            verify_hook_file_digest(&dir.path().join("missing-hook"), &digest),
            Err(ScriptDigestError::StoreUnreadable { .. })
        ));

        // Command-only digest helper still works and distinguishes sync vs async.
        let sync_spec = ProjectScriptSpec {
            id: "s".into(),
            name: "Setup".into(),
            command: "echo hi".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };
        let async_spec = ProjectScriptSpec {
            run_async: Some(true),
            ..sync_spec.clone()
        };
        let mut cmd_only = ApprovedScriptDigests::new();
        let sync_digest = cmd_only.approve_script(&sync_spec);
        assert_eq!(
            verify_setup_script_digest(&sync_spec, &cmd_only).unwrap(),
            sync_digest
        );
        assert_ne!(
            compute_script_sha256(&sync_spec),
            compute_script_sha256(&async_spec)
        );
    }
}
