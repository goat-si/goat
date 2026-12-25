//! Worktree tests that need the facade: a whole `Host`, core, the thread store, engines, projects or the
//! glue files (`wiring`, `inventory`, `remove_host`, `restore`). Split out of `worktree/tests.rs` when the
//! rest of the module moved to goat2-host-worktree (PART_HOT Wave 1b); the helpers at the top are copies of
//! that file's helpers.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::create::{CreateWorktreeInput, create_worktree, release_worktree};
use super::git::Git;
use super::prep_log::PreparationLog;
use super::setup_script::ProjectScriptSpec;

pub(super) fn sh(cwd: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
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
        gate_post_checkout_hook: false,
        reuse_existing_branch: false,
        adopt_existing_checkout: true,
        link_project_directories: true,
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
            extras: super::prepare::PrepareExtras { skip_setup: false, carry_snapshot: request.carry_snapshot.clone(), carry_snapshot_oid: request.carry_snapshot_oid.clone() },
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

#[test]
fn retry_skip_preserves_saved_fork_snapshot_options() {
    let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(
        serde_json::json!({"type":"worktree", "baseRef":"main", "branch":"fork"}),
    )
    .unwrap();
    let saved = super::wiring::StoredLaunch {
        strategy: strategy.clone(),
        extras: super::prepare::PrepareExtras {
            skip_setup: false,
            carry_snapshot: Some("refs/goat/snapshots/fork-test".into()),
            carry_snapshot_oid: Some("a".repeat(40)),
        },
        planned_branch: None,
        created: None,
        fork_admission: None,
    };
    let workspace = super::prepare::initial_workspace(Path::new("/project"), &strategy);
    let opts = crate::core::HostOptions::new(PathBuf::from("/data"), 1, "t".into(), "/tmp".into())
        .with_worktree_runtime(std::sync::Arc::new(crate::WorktreeRuntimeDispatch));
    let request = super::wiring::request(
        &opts,
        &workspace,
        Some(strategy),
        super::prepare::PrepareExtras {
            skip_setup: true,
            ..Default::default()
        },
        Some(&saved),
    )
    .unwrap();
    assert!(request.extras.skip_setup);
    assert_eq!(request.extras.carry_snapshot, saved.extras.carry_snapshot);
    assert_eq!(
        request.extras.carry_snapshot_oid,
        saved.extras.carry_snapshot_oid
    );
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
            skip_setup: false,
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
    super::setup_script::approve_project_setup_script(
        dir.path(),
        &root,
        &root,
        &ProjectScriptSpec {
            id: "Setup".into(),
            name: "Setup".into(),
            command: script,
            run_on_worktree_create: true,
            run_async: Some(false),
        },
    )
    .unwrap();
    std::fs::write(root.join("README.md"), b"carried\n").unwrap();
    let git = Git::default();
    let snapshot = super::carry::capture::capture_snapshot(&git, &root)
        .await
        .unwrap();
    let oid = snapshot.commit_oid.clone();
    let reference = snapshot.into_published();
    let strategy: goat2_contracts::WorkspaceStrategy = serde_json::from_value(serde_json::json!({"type":"worktree","baseRef":"main","branch":"setup-retry-carry","startFromOrigin":false})).unwrap();
    let extras = super::prepare::PrepareExtras {
        skip_setup: false,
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
            capability_ceiling: None,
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
            bot_work_kind: None,
            google_workspace_connectors: None,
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
    let opts = crate::core::HostOptions::new(dir.path().to_owned(), 1, "t".into(), "/tmp".into())
        .with_worktree_runtime(std::sync::Arc::new(crate::WorktreeRuntimeDispatch));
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
        skip_setup: false,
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
                capability_ceiling: None,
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
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let host = crate::core::Host::open(
        crate::core::HostOptions::new(dir.path().to_owned(), 2, "t".into(), "/tmp".into())
            .with_worktree_runtime(std::sync::Arc::new(crate::WorktreeRuntimeDispatch)),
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
        machine: None,
        skip_setup: None,
        expected_run_id: None,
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
        skip_setup: false,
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
            skip_setup: false,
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
        crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "test".into(), "/tmp".into())
            .with_worktree_runtime(std::sync::Arc::new(crate::WorktreeRuntimeDispatch)),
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

    #[tokio::test]
    async fn recorded_projectless_worktree_excludes_handmade_sibling() {
        let dir = tempfile::tempdir().unwrap();
        let root = repo(dir.path(), "project");
        let data = dir.path().join("data");
        let git = Git::default();
        let managed = make(&git, &root, &data, "owned").await;
        let sibling = dir.path().join("handmade");
        sh(
            &root,
            &[
                "worktree",
                "add",
                "-b",
                "handmade",
                sibling.to_str().unwrap(),
                "main",
            ],
        );
        super::super::managed_record::insert(&data, &managed, &root, "thread").unwrap();
        let ctx = InventoryContext {
            managed_records: super::super::managed_record::load(&data).unwrap(),
            ..Default::default()
        };
        let listed = scan(&git, &ctx, None).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            std::fs::canonicalize(&listed[0].entry.path).unwrap(),
            std::fs::canonicalize(&managed).unwrap()
        );
        assert!(listed[0].entry.managed);
        assert!(scan_one(&git, &ctx, &managed).await.unwrap().is_some());
        assert!(scan_one(&git, &ctx, &sibling).await.is_err());
        assert!(scan_one(&git, &ctx, &root).await.is_err());
        super::super::managed_record::retire(&data, &managed).unwrap();
        assert!(
            super::super::managed_record::load(&data)
                .unwrap()
                .is_empty()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn projectless_worktree_under_symlinked_parent_is_owned() {
        let dir = tempfile::tempdir().unwrap();
        let actual = dir.path().join("actual");
        std::fs::create_dir(&actual).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&actual, &link).unwrap();
        let root = repo(&link, "project");
        let data = link.join("data");
        let git = Git::default();
        let managed = make(&git, &root, &data, "owned-link").await;
        super::super::managed_record::insert(&data, &managed, &root, "thread").unwrap();
        let ctx = InventoryContext {
            managed_records: super::super::managed_record::load(&data).unwrap(),
            ..Default::default()
        };
        let listed = scan(&git, &ctx, None).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            std::fs::canonicalize(&listed[0].entry.path).unwrap(),
            std::fs::canonicalize(&managed).unwrap()
        );
        assert!(listed[0].entry.managed);
        assert!(scan_one(&git, &ctx, &managed).await.unwrap().is_some());
        super::super::managed_record::retire(&data, &managed).unwrap();
        assert!(
            super::super::managed_record::load(&data)
                .unwrap()
                .is_empty()
        );
    }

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
            managed_repos_root: None,
            managed_records: Vec::new(),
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
            managed_repos_root: None,
            managed_records: Vec::new(),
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

pub(super) mod removal_tests {
    use super::*;

    #[cfg(unix)]
    async fn peer_rejects_branch_flag(delete_branch: bool, delete_unsaved_branch: bool) {
        use crate::worktree::{
            managed_record,
            remove_host::{
                Receipt, RemoveRefusal, RemoveRequest, find_receipt,
                host_remove_worktree_peer_keyed, record_receipt,
            },
        };
        let f = fixture().await;
        let wt = worktree(&f, "peer-no-branch-deletion").await;
        seed_adoption_cards(
            &f,
            &[("peer-no-branch-thread", &wt, "peer-no-branch-deletion")],
        );
        let host = empty_host(&f).await;
        wait_for_adoption(&f.data).await;
        managed_record::insert(&f.data, &wt, &f.root, "peer-no-branch-thread").unwrap();
        let records = std::fs::read(f.data.join("worktrees/managed.json")).unwrap();
        let head = sh(&wt, &["rev-parse", "HEAD"]);
        let branch = sh(&f.root, &["rev-parse", "peer-no-branch-deletion"]);
        let request = RemoveRequest {
            thread_id: Some("peer-no-branch-thread".into()),
            delete_branch,
            delete_unsaved_branch,
            ..Default::default()
        };
        assert!(matches!(
            host_remove_worktree_peer_keyed(&host, "branch-refused", "args", &request).await,
            Err(RemoveRefusal::RemoteBranchDeletionUnsupported)
        ));
        assert!(wt.exists());
        assert_eq!(sh(&wt, &["rev-parse", "HEAD"]), head);
        assert_eq!(
            sh(&f.root, &["rev-parse", "peer-no-branch-deletion"]),
            branch
        );
        assert_eq!(
            std::fs::read(f.data.join("worktrees/managed.json")).unwrap(),
            records
        );
        assert!(find_receipt(&f.data, "branch-refused").unwrap().is_none());
        record_receipt(
            &f.data,
            Receipt {
                key: "existing".into(),
                args: "different".into(),
                at_ms: crate::worktree::snapshot::now_ms(),
                removal: None,
                unknown: Some("pending".into()),
            },
        )
        .unwrap();
        let receipts = std::fs::read(f.data.join("worktree-removals.json")).unwrap();
        assert!(matches!(
            host_remove_worktree_peer_keyed(&host, "existing", "args", &request).await,
            Err(RemoveRefusal::RemoteBranchDeletionUnsupported)
        ));
        assert_eq!(
            std::fs::read(f.data.join("worktree-removals.json")).unwrap(),
            receipts
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn peer_rejects_delete_branch_flag() {
        peer_rejects_branch_flag(true, false).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn peer_rejects_delete_unsaved_branch_flag() {
        peer_rejects_branch_flag(false, true).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn removal_refuses_dirty_after_probe() {
        use crate::worktree::{
            managed_record,
            remove_host::{RemoveRequest, host_remove_worktree_peer_keyed, test_hooks},
        };
        let f = fixture().await;
        let wt = worktree(&f, "late-dirty").await;
        seed_adoption_cards(&f, &[("late-dirty-thread", &wt, "late-dirty")]);
        let host = empty_host(&f).await;
        wait_for_adoption(&f.data).await;
        managed_record::insert(&f.data, &wt, &f.root, "late-dirty-thread").unwrap();
        let path = wt.clone();
        test_hooks::install(
            &wt,
            "after_probe",
            Box::new(move || std::fs::write(path.join("new-file"), b"unsaved").unwrap()),
        );
        let request = RemoveRequest {
            thread_id: Some("late-dirty-thread".into()),
            ..Default::default()
        };
        assert!(
            host_remove_worktree_peer_keyed(&host, "late-dirty-key", "args", &request)
                .await
                .is_err()
        );
        assert_eq!(std::fs::read(wt.join("new-file")).unwrap(), b"unsaved");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn peer_removal_concurrent_same_key_replays_and_conflicts() {
        use crate::worktree::{
            managed_record,
            remove_host::{RemoveRefusal, RemoveRequest, host_remove_worktree_peer_keyed},
        };
        let f = fixture().await;
        let wt = worktree(&f, "peer-replay").await;
        seed_adoption_cards(&f, &[("peer-replay-thread", &wt, "peer-replay")]);
        let host = empty_host(&f).await;
        wait_for_adoption(&f.data).await;
        managed_record::insert(&f.data, &wt, &f.root, "peer-replay-thread").unwrap();
        let request = RemoveRequest {
            thread_id: Some("peer-replay-thread".into()),
            ..Default::default()
        };
        let (first, second, different) = tokio::join!(
            host_remove_worktree_peer_keyed(&host, "peer-replay-key", "same", &request),
            host_remove_worktree_peer_keyed(&host, "peer-replay-key", "same", &request),
            host_remove_worktree_peer_keyed(&host, "peer-replay-key", "different", &request),
        );
        let first = first.unwrap();
        let second = second.unwrap();
        assert_eq!(
            serde_json::to_value(first).unwrap(),
            serde_json::to_value(second).unwrap()
        );
        assert!(matches!(different, Err(RemoveRefusal::Conflict(_))));
        assert!(!wt.exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn peer_removal_refuses_missing_corrupt_and_replaced_records_without_receipt() {
        use crate::worktree::{
            managed_record,
            remove_host::{RemoveRequest, find_receipt, host_remove_worktree_peer_keyed},
        };
        let f = fixture().await;
        let wt = worktree(&f, "peer-original").await;
        seed_adoption_cards(&f, &[("peer-thread", &wt, "peer-original")]);
        let host = empty_host(&f).await;
        wait_for_adoption(&f.data).await;
        managed_record::retire(&f.data, &wt).unwrap();
        let request = RemoveRequest {
            thread_id: Some("peer-thread".into()),
            ..Default::default()
        };
        assert!(
            host_remove_worktree_peer_keyed(&host, "missing", "args", &request)
                .await
                .is_err()
        );
        assert!(wt.exists());
        assert!(find_receipt(&f.data, "missing").unwrap().is_none());
        managed_record::insert(&f.data, &wt, &f.root, "peer-thread").unwrap();
        let guard = crate::worktree::wiring::WorkspaceChangeGuard::acquire(
            &host,
            &goat2_contracts::ThreadId::from("peer-thread"),
        )
        .unwrap();
        assert!(
            host_remove_worktree_peer_keyed(&host, "binding", "args", &request)
                .await
                .is_err()
        );
        assert!(wt.exists());
        assert!(find_receipt(&f.data, "binding").unwrap().is_none());
        drop(guard);
        let record_file = f.data.join("worktrees/managed.json");
        let valid = std::fs::read(&record_file).unwrap();
        std::fs::write(&record_file, b"invalid").unwrap();
        assert!(
            host_remove_worktree_peer_keyed(&host, "corrupt", "args", &request)
                .await
                .is_err()
        );
        assert!(wt.exists());
        assert!(find_receipt(&f.data, "corrupt").unwrap().is_none());
        std::fs::write(&record_file, valid).unwrap();
        sh(&f.root, &["worktree", "remove", wt.to_str().unwrap()]);
        sh(
            &f.root,
            &[
                "worktree",
                "add",
                "-b",
                "peer-replacement",
                wt.to_str().unwrap(),
                "main",
            ],
        );
        assert!(
            host_remove_worktree_peer_keyed(&host, "replaced", "args", &request)
                .await
                .is_err()
        );
        assert!(wt.exists());
        assert!(find_receipt(&f.data, "replaced").unwrap().is_none());
    }

    fn seed_adoption_cards(f: &Fixture, cards: &[(&str, &Path, &str)]) {
        use crate::store::{LaneAStore, ThreadStore};
        use goat2_contracts::{
            EngineConfig, FollowUpMode, ThreadCreated, ThreadId, ThreadKind, ThreadWorkspace,
        };
        let (store, _) = LaneAStore::open(&f.data).unwrap();
        for (id, path, branch) in cards {
            let workspace: ThreadWorkspace = serde_json::from_value(serde_json::json!({
                "mode": "worktree", "root": f.root, "worktreePath": path, "branch": branch,
                "baseRef": null, "managed": true, "preparation": null
            }))
            .unwrap();
            let engine: EngineConfig = serde_json::from_value(serde_json::json!({
                "providerInstanceId": "codex", "modelSelection": {"instanceId": "codex", "model": "test"},
                "runtimeMode": "full-access", "cwd": f.root
            })).unwrap();
            store
                .create(
                    &ThreadId::from(*id),
                    ThreadCreated {
                        capability_ceiling: None,
                        kind: ThreadKind::User,
                        title: (*id).into(),
                        project_id: None,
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
                        bot_work_kind: None,
                        google_workspace_connectors: None,
                    },
                )
                .unwrap();
        }
    }

    async fn wait_for_adoption(data: &Path) {
        for _ in 0..200 {
            if let Ok(bytes) = std::fs::read(data.join("worktrees/managed.json"))
                && serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["adoptionComplete"]
                    == true
            {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("startup did not finish managed worktree adoption");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn worktree_adoption_host_accepts_symlinked_data_ancestor() {
        use crate::worktree::managed_record;
        let dir = tempfile::tempdir().unwrap();
        let actual = dir.path().join("actual");
        std::fs::create_dir(&actual).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&actual, &link).unwrap();
        let root = repo(&actual, "project");
        let f = Fixture {
            _dir: dir,
            root,
            data: link.join("data"),
            git: Git::default(),
        };
        let wt = worktree(&f, "ancestor-link").await;
        let physical = std::fs::canonicalize(&wt).unwrap();
        let physical_root = std::fs::canonicalize(f.data.join("worktrees")).unwrap();
        let linked_path = f
            .data
            .join("worktrees")
            .join(physical.strip_prefix(physical_root).unwrap());
        seed_adoption_cards(&f, &[("thr_ancestor_link", &linked_path, "ancestor-link")]);
        let _host = empty_host(&f).await;
        wait_for_adoption(&f.data).await;
        let records = managed_record::load(&f.data).unwrap();
        assert_eq!(records.len(), 1);
        assert!(managed_record::owns(&records[0], &linked_path));
        assert!(managed_record::owns(&records[0], &physical));
    }

    #[tokio::test]
    async fn worktree_adoption_host_removes_and_restart_does_not_revive() {
        use crate::worktree::{
            managed_record,
            remove_host::{RemoveRequest, host_remove_worktree},
        };
        let f = fixture().await;
        let wt = worktree(&f, "adopted").await;
        let retired = worktree(&f, "retired").await;
        seed_adoption_cards(
            &f,
            &[
                ("thr_adopted", &wt, "adopted"),
                ("thr_retired", &retired, "retired"),
            ],
        );
        let host = empty_host(&f).await;
        wait_for_adoption(&f.data).await;
        let records = managed_record::load(&f.data).unwrap();
        assert!(records.iter().any(|r| managed_record::owns(r, &wt)));
        assert!(records.iter().any(|r| managed_record::owns(r, &retired)));
        host_remove_worktree(
            &host,
            &RemoveRequest {
                path: Some(wt.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(!wt.exists());
        managed_record::retire(&f.data, &retired).unwrap();
        drop(host);
        let host2 = empty_host(&f).await;
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            host2.forge_state().adoption_done().notified(),
        )
        .await
        .unwrap();
        assert!(retired.exists());
        assert!(managed_record::load(&f.data).unwrap().is_empty());
    }

    #[tokio::test]
    async fn worktree_adoption_host_refuses_unverified_cards() {
        use crate::worktree::managed_record;
        let f = fixture().await;
        let valid = worktree(&f, "valid").await;
        let wrong = worktree(&f, "wrong").await;
        let linked = worktree(&f, "linked").await;
        let broken = worktree(&f, "broken").await;
        let missing_link = worktree(&f, "missing-link").await;
        let gone = worktree(&f, "gone").await;
        let outside = f._dir.path().join("outside");
        sh(
            &f.root,
            &[
                "worktree",
                "add",
                "-b",
                "outside",
                outside.to_str().unwrap(),
                "main",
            ],
        );
        let alias = linked.parent().unwrap().join("alias");
        std::os::unix::fs::symlink(&linked, &alias).unwrap();
        let admin = |path: &Path| {
            let gitfile = std::fs::read_to_string(path.join(".git")).unwrap();
            PathBuf::from(gitfile.trim().strip_prefix("gitdir: ").unwrap())
        };
        std::fs::write(
            admin(&broken).join("gitdir"),
            outside.join(".git").to_string_lossy().as_bytes(),
        )
        .unwrap();
        std::fs::remove_file(admin(&missing_link).join("gitdir")).unwrap();
        sh(&f.root, &["worktree", "remove", gone.to_str().unwrap()]);
        seed_adoption_cards(
            &f,
            &[
                ("thr_valid", &valid, "valid"),
                ("thr_wrong", &wrong, "different"),
                ("thr_alias", &alias, "linked"),
                ("thr_broken", &broken, "broken"),
                ("thr_missing_link", &missing_link, "missing-link"),
                ("thr_gone", &gone, "gone"),
                ("thr_outside", &outside, "outside"),
            ],
        );
        let _host = empty_host(&f).await;
        wait_for_adoption(&f.data).await;
        let records = managed_record::load(&f.data).unwrap();
        assert_eq!(records.len(), 1);
        assert!(managed_record::owns(&records[0], &valid));
        for path in [&wrong, &alias, &broken, &missing_link, &gone, &outside] {
            assert!(!records.iter().any(|r| r.worktree_path == *path));
        }
    }

    #[tokio::test]
    async fn worktree_startup_records_adoption_marker() {
        let f = fixture().await;
        let _host = empty_host(&f).await;
        for _ in 0..100 {
            if let Ok(bytes) = std::fs::read(f.data.join("worktrees/managed.json")) {
                let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                if value["adoptionComplete"] == true {
                    return;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("startup did not record the adoption marker");
    }

    #[tokio::test]
    async fn worktree_replaced_or_symlinked_path_is_refused() {
        use crate::worktree::{
            managed_record,
            remove_host::{RemoveRequest, host_remove_worktree},
        };
        let f = fixture().await;
        let wt = worktree(&f, "original").await;
        managed_record::insert(&f.data, &wt, &f.root, "thread").unwrap();
        sh(&f.root, &["worktree", "remove", wt.to_str().unwrap()]);
        sh(
            &f.root,
            &[
                "worktree",
                "add",
                "-b",
                "replacement",
                wt.to_str().unwrap(),
                "main",
            ],
        );
        let host = empty_host(&f).await;
        let request = RemoveRequest {
            path: Some(wt.clone()),
            ..Default::default()
        };
        assert!(host_remove_worktree(&host, &request).await.is_err());
        assert!(wt.exists());
        sh(&f.root, &["worktree", "remove", wt.to_str().unwrap()]);
        let other = worktree(&f, "other").await;
        std::os::unix::fs::symlink(&other, &wt).unwrap();
        assert!(host_remove_worktree(&host, &request).await.is_err());
        assert!(other.exists());
    }

    #[test]
    fn worktree_legacy_array_record_remains_readable() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("worktrees")).unwrap();
        std::fs::write(dir.path().join("worktrees/managed.json"), br#"[{"worktreePath":"/old","mainCheckout":"/repo","threadId":"thread","createdAt":1}]"#).unwrap();
        let records = crate::worktree::managed_record::load(dir.path()).unwrap();
        assert_eq!(records.len(), 1);
        assert!(!crate::worktree::managed_record::owns(
            &records[0],
            Path::new("/old")
        ));
    }

    async fn empty_host(f: &Fixture) -> crate::core::Host {
        let (store, _) = crate::store::LaneAStore::open(&f.data).unwrap();
        let opts = crate::core::HostOptions::new(
            f.data.clone(),
            1,
            "token".into(),
            f.root.display().to_string(),
        )
        .with_worktree_runtime(std::sync::Arc::new(crate::WorktreeRuntimeDispatch));
        crate::core::Host::open(
            opts,
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(
                crate::engine::fake::FakeScript::default(),
            )),
            crate::stall::StallRecorder::open(&f.data).unwrap(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn worktree_projectless_removal_and_cleanup_inventory() {
        use crate::worktree::{
            inventory::{host_context, scan_with},
            managed_record,
            remove_host::{RemoveRequest, host_remove_worktree},
        };
        let f = fixture().await;
        let wt = worktree(&f, "owned").await;
        let sibling = f._dir.path().join("sibling");
        sh(
            &f.root,
            &[
                "worktree",
                "add",
                "-b",
                "sibling",
                sibling.to_str().unwrap(),
                "main",
            ],
        );
        managed_record::insert(&f.data, &wt, &f.root, "thread").unwrap();
        let host = empty_host(&f).await;
        let ctx = host_context(&host).unwrap();
        let facts = scan_with(&f.git, &ctx, None, false).await.unwrap();
        assert!(
            facts
                .iter()
                .any(|f| std::fs::canonicalize(&f.entry.path).ok()
                    == std::fs::canonicalize(&wt).ok()
                    && f.entry.managed
                    && !f.entry.main)
        );
        let request = |path: PathBuf| RemoveRequest {
            path: Some(path),
            ..Default::default()
        };
        let refused = host_remove_worktree(&host, &request(sibling.clone()))
            .await
            .unwrap_err();
        assert!(
            refused
                .message()
                .contains("not a repository of a GOAT project")
        );
        assert!(sibling.exists());
        host_remove_worktree(&host, &request(wt.clone()))
            .await
            .unwrap();
        assert!(!wt.exists());
        assert!(managed_record::load(&f.data).unwrap().is_empty());
    }

    #[tokio::test]
    async fn worktree_corrupt_ownership_does_not_block_registered_project() {
        use crate::projects::{ProjectCreate, Projects, ProjectsOptions};
        use crate::worktree::remove_host::{RemoveRequest, host_remove_worktree};
        let f = fixture().await;
        let wt = worktree(&f, "registered").await;
        let projects = Projects::open(ProjectsOptions::for_data_dir(&f.data)).unwrap();
        projects
            .create(ProjectCreate {
                project_id: goat2_contracts::ProjectId::new("proj"),
                title: goat2_contracts::ProjectText::parse("proj").unwrap(),
                workspace_root: f.root.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();
        drop(projects);
        std::fs::write(f.data.join("worktrees/managed.json"), b"invalid").unwrap();
        let host = empty_host(&f).await;
        host_remove_worktree(
            &host,
            &RemoveRequest {
                path: Some(wt.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert!(!wt.exists());
    }

    pub(in crate::worktree) struct Fixture {
        _dir: tempfile::TempDir,
        pub(in crate::worktree) root: PathBuf,
        pub(in crate::worktree) data: PathBuf,
        git: Git,
    }

    pub(in crate::worktree) async fn fixture() -> Fixture {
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

    pub(in crate::worktree) async fn worktree(f: &Fixture, branch: &str) -> PathBuf {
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
                    capability_ceiling: None,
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
                    bot_work_kind: None,
                    google_workspace_connectors: None,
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
        )
        .with_worktree_runtime(std::sync::Arc::new(crate::WorktreeRuntimeDispatch));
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

        let terminals: Arc<TerminalService> = host.files_state().terminals().clone();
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
        host.runtime_table()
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
        host.runtime_table()
            .lock()
            .unwrap()
            .get_mut(&tid)
            .unwrap()
            .session_alive = false;
        // C4 (GOAT2_POOL=1): inside an MCP call of the Pool's main bot whose brain permit ran
        // out, the removal, a cleanup sweep and the terminal operations change nothing.
        {
            use goat2_host_ports::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE};
            let passed = BrainDeadline {
                until: std::time::Instant::now() + std::time::Duration::from_secs(60),
                until_wall_ms: goat2_host_ports::brain_deadline::wall_now_ms() - 1,
            };
            CALL_BRAIN_DEADLINE
                .scope(passed, async {
                    let refused = host_remove_worktree(
                        &host,
                        &RemoveRequest {
                            path: Some(wt.clone()),
                            ..Default::default()
                        },
                    )
                    .await
                    .unwrap_err();
                    assert!(
                        matches!(refused, RemoveRefusal::BrainFenced(_)),
                        "{refused:?}"
                    );
                    assert!(wt.exists(), "the worktree is still there");
                    assert!(matches!(
                        terminals.write_for_mcp(&t_wt.address, b"x", 80, 24).await,
                        Err(crate::terminal::TerminalError::BrainDeadline)
                            | Err(crate::terminal::TerminalError::Core(
                                crate::terminal::HcError::BrainDeadline
                            ))
                    ));
                    assert!(matches!(
                        terminals.close(&t_sibling.address).await,
                        Err(crate::terminal::TerminalError::BrainDeadline)
                            | Err(crate::terminal::TerminalError::Core(
                                crate::terminal::HcError::BrainDeadline
                            ))
                    ));
                    assert!(matches!(
                        terminals.clear(&t_sub.address).await,
                        Err(crate::terminal::TerminalError::BrainDeadline)
                            | Err(crate::terminal::TerminalError::Core(
                                crate::terminal::HcError::BrainDeadline
                            ))
                    ));
                })
                .await;
            let log = core.log();
            for addr in [&t_wt.address, &t_sub.address, &t_sibling.address] {
                assert!(!log.contains(&format!("kill {addr}")), "{log:?}");
            }
            assert_eq!(terminals.list(tid.as_str()).await.unwrap().len(), 3);
        }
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
    // GOAT 1 #3690 (P1-04.2): a restore that sets a folder aside (a folder left with only node_modules
    // or .next, restore.rs move_leftovers_aside) must not leave the thread's terminals running in the
    // moved folder under its old name: as a removal does (remove_host.rs still_free), the host closes
    // its terminals inside the folder right before it moves, and leaves others alone.
    #[tokio::test]
    async fn restore_closes_terminals_in_a_folder_it_sets_aside() {
        use std::sync::Arc;

        use goat2_contracts::{
            EngineConfig, FollowUpMode, ProjectId, ProjectText, ThreadCreated, ThreadId,
            ThreadKind, ThreadWorkspace, WorkspaceRestoreMode,
        };
        use serde_json::json;

        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::projects::{ProjectCreate, Projects, ProjectsOptions};
        use crate::stall::StallRecorder;
        use crate::store::{LaneAStore, ThreadStore};
        use crate::terminal::fake_core::FakeCore;
        use crate::terminal::{TerminalConfig, TerminalService};
        use crate::worktree::restore::restore_thread_workspace;

        let f = fixture().await;
        let wt = worktree(&f, "r/term-restore").await;
        let sibling = f.data.join("worktrees").join("term-restore-sibling");
        std::fs::create_dir_all(&sibling).unwrap();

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
            "branch": "r/term-restore",
            "baseRef": null,
            "managed": true,
            "preparation": null
        }))
        .unwrap();
        let tid = ThreadId::from("thr_wt_restore_term");
        store
            .create(
                &tid,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: "wt restore term".into(),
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
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();

        // The checkout went (removed outside GOAT); a tool left only node_modules in its folder.
        sh(
            &f.root,
            &["worktree", "remove", "--force", &wt.to_string_lossy()],
        );
        let leftovers = wt.join("node_modules");
        std::fs::create_dir_all(&leftovers).unwrap();

        // A live terminal this host does not own (another GOAT server's, the person's own) inside
        // the folder: the one per-user terminal daemon lists it (R2, macmini @495a05cf7c).
        let mut not_ours = crate::terminal::fake_core::record("t1", json!({}), "live");
        not_ours["cwd"] = json!(leftovers.display().to_string());
        let core = FakeCore::start(vec![not_ours]).await;
        let mut opts = HostOptions::new(
            f.data.clone(),
            1,
            "token".into(),
            f.root.display().to_string(),
        )
        .with_worktree_runtime(std::sync::Arc::new(crate::WorktreeRuntimeDispatch));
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

        let terminals: Arc<TerminalService> = host.files_state().terminals().clone();
        let refused = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Restore)
            .await
            .unwrap_err();
        assert!(
            refused
                .message
                .contains("A terminal that is not this thread"),
            "{refused:?}"
        );
        assert!(leftovers.is_dir() && !wt.join(".git").exists());
        core.finish("t1", "exited", Some(0));
        let t_wt = terminals
            .open(tid.as_str(), &wt.display().to_string(), vec![], 80, 24)
            .await
            .unwrap();
        let t_inside = terminals
            .open(
                tid.as_str(),
                &leftovers.display().to_string(),
                vec![],
                80,
                24,
            )
            .await
            .unwrap();
        let t_sibling = terminals
            .open(tid.as_str(), &sibling.display().to_string(), vec![], 80, 24)
            .await
            .unwrap();

        // R1 (macmini @7299347eaa): no terminal opens while a restore or removal holds the folder.
        {
            let held = crate::worktree::lease::try_lease(&wt).unwrap();
            let refused = terminals
                .open(tid.as_str(), &wt.display().to_string(), vec![], 80, 24)
                .await
                .unwrap_err();
            assert!(
                matches!(refused, crate::terminal::TerminalError::Cwd(_)),
                "{refused:?}"
            );
            drop(held);
        }
        // A live terminal of another thread inside the folder refuses the move: nothing is killed
        // and nothing moves.
        let t_other = terminals
            .open(
                "thr_someone_else",
                &leftovers.display().to_string(),
                vec![],
                80,
                24,
            )
            .await
            .unwrap();
        let refused = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Restore)
            .await
            .unwrap_err();
        assert!(
            refused
                .message
                .contains("A terminal that is not this thread"),
            "{refused:?}"
        );
        assert!(leftovers.is_dir() && !wt.join(".git").exists());
        assert!(
            !core.log().iter().any(|l| l.starts_with("kill ")),
            "{:?}",
            core.log()
        );
        terminals.close(&t_other.address).await.unwrap();

        let restored = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Restore)
            .await
            .expect("restore");
        assert!(wt.join(".git").exists(), "{restored:?}");

        let log = core.log();
        for addr in [&t_wt.address, &t_inside.address] {
            assert!(
                log.contains(&format!("kill {addr}")),
                "a terminal kept its shell in the set-aside folder: {log:?}"
            );
        }
        assert!(
            !log.contains(&format!("kill {}", t_sibling.address)),
            "{log:?}"
        );
        let remaining = terminals.list(tid.as_str()).await.unwrap();
        assert_eq!(remaining.len(), 1, "{remaining:?}");
        assert_eq!(remaining[0].address, t_sibling.address);

        host.shutdown().await;
    }
    /// A Host bound to one thread on a managed worktree of the fixture's project (no terminals).
    pub(in crate::worktree) async fn worktree_thread_host(
        f: &Fixture,
        wt: &Path,
        branch: &str,
        tid: &goat2_contracts::ThreadId,
    ) -> crate::core::Host {
        worktree_thread_host_with_scripts(f, wt, branch, tid, serde_json::Value::Null).await
    }

    /// As `worktree_thread_host`, with the project's scripts (a JSON array, or null for none).
    async fn worktree_thread_host_with_scripts(
        f: &Fixture,
        wt: &Path,
        branch: &str,
        tid: &goat2_contracts::ThreadId,
        scripts: serde_json::Value,
    ) -> crate::core::Host {
        use crate::engine::fake::{FakeEngine, FakeScript};
        let fake = std::sync::Arc::new(FakeEngine::new(FakeScript::default()));
        worktree_thread_host_with_engine(f, wt, branch, tid, scripts, fake).await
    }

    /// As `worktree_thread_host_with_scripts`, on the given fake engine.
    async fn worktree_thread_host_with_engine(
        f: &Fixture,
        wt: &Path,
        branch: &str,
        tid: &goat2_contracts::ThreadId,
        scripts: serde_json::Value,
        fake: Arc<crate::engine::fake::FakeEngine>,
    ) -> crate::core::Host {
        use goat2_contracts::{
            EngineConfig, FollowUpMode, ProjectId, ProjectText, ThreadCreated, ThreadKind,
            ThreadWorkspace,
        };
        use serde_json::json;

        use crate::core::{Host, HostOptions};
        use crate::projects::{ProjectCreate, Projects, ProjectsOptions};
        use crate::stall::StallRecorder;
        use crate::store::{LaneAStore, ThreadStore};

        let projects = Projects::open(ProjectsOptions::for_data_dir(&f.data)).unwrap();
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new("proj"),
                title: ProjectText::parse("proj").unwrap(),
                workspace_root: f.root.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: (!scripts.is_null()).then(|| serde_json::from_value(scripts).unwrap()),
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
            "branch": branch,
            "baseRef": null,
            "managed": true,
            "preparation": null
        }))
        .unwrap();
        store
            .create(
                tid,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    bot_work_kind: None,
                    title: "fresh".into(),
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
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        let opts = HostOptions::new(
            f.data.clone(),
            1,
            "token".into(),
            f.root.display().to_string(),
        )
        .with_worktree_runtime(std::sync::Arc::new(crate::WorktreeRuntimeDispatch));
        let host = Host::open(
            opts,
            Arc::new(store),
            fake,
            StallRecorder::open(&f.data).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        host
    }

    /// Storage Cleanup's removal of the thread's worktree: snapshot, then rename to trash.
    async fn clean_up(f: &Fixture, host: &crate::core::Host, wt: &Path, branch: &str, tid: &str) {
        use crate::worktree::handles::OpenHandles;
        use crate::worktree::removal::{RemovalInput, RemovalOutcome, remove};
        let input = RemovalInput {
            thread_id: tid.into(),
            project_id: Some("proj".into()),
            worktree_path: wt.to_path_buf(),
            branch: Some(branch.into()),
            base_ref: None,
            reason: "test cleanup".into(),
            trash_root: f.data.join("trash").join("worktrees"),
            moved_check: None,
        };
        let complete = OpenHandles {
            complete: true,
            holders: Vec::new(),
        };
        let out = remove(
            &f.git,
            host.forge_state().worktree_snapshots(),
            &input,
            Some(&complete),
            async || None,
        )
        .await;
        assert!(matches!(out, RemovalOutcome::Removed { .. }), "{out:?}");
        assert!(!wt.exists());
    }

    // GOAT 1 #3666: "Start in a new worktree" after Storage Cleanup brings the cleanup snapshot along
    // (tracked and untracked changes and the index, verified as Restore verifies one). A branch that
    // moved since starts fresh without it, as before: that is the way out when Restore refuses the
    // snapshot, and the snapshot ref stays for manual recovery.
    #[tokio::test]
    async fn start_fresh_brings_back_the_cleanup_snapshot_and_skips_it_on_a_moved_branch() {
        use goat2_contracts::{ThreadId, WorkspaceRestoreMode, WorkspaceRestoredFrom};

        use crate::worktree::restore::restore_thread_workspace;

        let f = fixture().await;
        let wt = worktree(&f, "r/fresh-snap").await;
        std::fs::write(wt.join("README.md"), "edited, never committed\n").unwrap();
        std::fs::write(wt.join("new.txt"), "untracked\n").unwrap();
        std::fs::write(wt.join("staged.txt"), "staged\n").unwrap();
        sh(&wt, &["add", "staged.txt"]);
        let tid = ThreadId::from("thr_fresh_snapshot");
        let host = worktree_thread_host(&f, &wt, "r/fresh-snap", &tid).await;
        clean_up(&f, &host, &wt, "r/fresh-snap", tid.as_str()).await;

        let fresh = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Fresh)
            .await
            .expect("start fresh");
        assert_eq!(
            fresh.restored_from,
            WorkspaceRestoredFrom::Snapshot,
            "{fresh:?}"
        );
        let new_path = std::path::PathBuf::from(fresh.worktree_path.0.clone());
        assert_ne!(new_path, wt);
        assert_eq!(
            std::fs::read_to_string(new_path.join("README.md")).unwrap(),
            "edited, never committed\n"
        );
        assert_eq!(
            std::fs::read_to_string(new_path.join("new.txt")).unwrap(),
            "untracked\n"
        );
        assert_eq!(
            sh(&new_path, &["diff", "--cached", "--name-only"]),
            "staged.txt"
        );
        host.shutdown().await;

        // The other order: the branch moved after the cleanup; the snapshot no longer applies.
        let f = fixture().await;
        let wt = worktree(&f, "r/fresh-moved").await;
        std::fs::write(wt.join("README.md"), "edited\n").unwrap();
        let tid = ThreadId::from("thr_fresh_moved");
        let host = worktree_thread_host(&f, &wt, "r/fresh-moved", &tid).await;
        clean_up(&f, &host, &wt, "r/fresh-moved", tid.as_str()).await;
        std::fs::write(f.root.join("other.txt"), "moved on\n").unwrap();
        sh(&f.root, &["add", "other.txt"]);
        sh(&f.root, &["commit", "-q", "-m", "moved"]);
        sh(&f.root, &["branch", "-f", "r/fresh-moved", "HEAD"]);
        let snapshot_refs = sh(
            &f.root,
            &["for-each-ref", "--format=%(refname)", "refs/goat"],
        );
        assert!(!snapshot_refs.is_empty(), "the cleanup left a snapshot ref");
        let fresh = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Fresh)
            .await
            .expect("start fresh on the moved branch");
        assert_ne!(
            fresh.restored_from,
            WorkspaceRestoredFrom::Snapshot,
            "{fresh:?}"
        );
        let new_path = std::path::PathBuf::from(fresh.worktree_path.0.clone());
        assert_eq!(
            std::fs::read_to_string(new_path.join("other.txt")).unwrap(),
            "moved on\n"
        );
        assert_ne!(
            std::fs::read_to_string(new_path.join("README.md")).unwrap(),
            "edited\n"
        );
        assert_eq!(
            sh(
                &f.root,
                &["for-each-ref", "--format=%(refname)", "refs/goat"]
            ),
            snapshot_refs,
            "the snapshot ref stays for manual recovery"
        );
        host.shutdown().await;
    }

    /// A snapshot workspace stays one through both restores: no `symlinkDirectories` link back into the
    /// source, and still marked, so its next session is told to leave the source alone.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_restored_snapshot_workspace_stays_apart_from_its_source() {
        use crate::worktree::restore::restore_thread_workspace;
        use goat2_contracts::{ThreadId, WorkspaceRestoreMode};
        use goat2_host_worktree::prepare::{is_snapshot, snapshot_note};

        for (branch, mode, snapshot) in [
            ("r/snap-in-place", WorkspaceRestoreMode::Restore, true),
            ("r/snap-fresh", WorkspaceRestoreMode::Fresh, true),
            // The setting is live here: an ordinary worktree gets its link back.
            ("r/plain-in-place", WorkspaceRestoreMode::Restore, false),
        ] {
            let f = fixture().await;
            std::fs::write(f.root.join(".gitignore"), "node_modules\n").unwrap();
            std::fs::write(
                f.root.join("goat.json"),
                r#"{"symlinkDirectories":["node_modules"]}"#,
            )
            .unwrap();
            sh(&f.root, &["add", "."]);
            sh(&f.root, &["commit", "-q", "-m", "links"]);
            std::fs::create_dir(f.root.join("node_modules")).unwrap();
            let wt = worktree(&f, branch).await;
            let tid = ThreadId::from(format!("thr_{}", branch.replace(['/', '-'], "_")));
            let host = worktree_thread_host(&f, &wt, branch, &tid).await;
            if snapshot {
                let mut workspace = host.store().card(&tid).unwrap().workspace.unwrap();
                workspace.note = Some(snapshot_note(&f.root));
                host.append(
                    &tid,
                    vec![goat2_host_worktree::stored_launch::workspace_changed(
                        workspace,
                    )],
                )
                .unwrap();
            }
            clean_up(&f, &host, &wt, branch, tid.as_str()).await;
            let restored = restore_thread_workspace(&host, &tid, mode)
                .await
                .expect("restore");
            let folder = PathBuf::from(restored.worktree_path.0);
            assert_eq!(
                folder.join("node_modules").is_symlink(),
                !snapshot,
                "{branch}"
            );
            let workspace = host.store().card(&tid).unwrap().workspace.unwrap();
            assert_eq!(is_snapshot(&workspace), snapshot, "{branch}");
            host.shutdown().await;
        }
    }

    // #3666 R1 P1: the latest snapshot of the thread is one of an earlier worktree (the new one was
    // later deleted by hand without a snapshot); a second fresh start must not bring it back.
    #[tokio::test]
    async fn start_fresh_never_brings_back_a_snapshot_of_an_earlier_worktree() {
        use goat2_contracts::{ThreadId, WorkspaceRestoreMode, WorkspaceRestoredFrom};

        use crate::worktree::restore::restore_thread_workspace;

        let f = fixture().await;
        let wt = worktree(&f, "r/fresh-stale").await;
        std::fs::write(wt.join("README.md"), "old worktree edit\n").unwrap();
        let tid = ThreadId::from("thr_fresh_stale");
        let host = worktree_thread_host(&f, &wt, "r/fresh-stale", &tid).await;
        clean_up(&f, &host, &wt, "r/fresh-stale", tid.as_str()).await;
        let first = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Fresh)
            .await
            .expect("first fresh start");
        assert_eq!(first.restored_from, WorkspaceRestoredFrom::Snapshot);
        let second_path = std::path::PathBuf::from(first.worktree_path.0.clone());
        // The person throws that edit away and deletes the folder by hand: no new snapshot.
        std::fs::remove_dir_all(&second_path).unwrap();

        let again = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Fresh)
            .await
            .expect("second fresh start");
        assert_ne!(
            again.restored_from,
            WorkspaceRestoredFrom::Snapshot,
            "{again:?}"
        );
        let third_path = std::path::PathBuf::from(again.worktree_path.0.clone());
        assert_ne!(
            std::fs::read_to_string(third_path.join("README.md")).unwrap(),
            "old worktree edit\n"
        );
        host.shutdown().await;
    }

    // #3666 R1 P1: a setup script that rewrites a file the snapshot brought back fails the fresh
    // start's final check, as Restore's does, instead of reporting the snapshot as restored.
    #[tokio::test]
    async fn start_fresh_fails_when_the_setup_script_rewrites_the_restored_snapshot() {
        use goat2_contracts::{ThreadId, WorkspaceRestoreMode};

        use crate::worktree::restore::{RestoreErrorKind, restore_thread_workspace};

        let f = fixture().await;
        let wt = worktree(&f, "r/fresh-setup").await;
        std::fs::write(wt.join("README.md"), "restored edit\n").unwrap();
        let tid = ThreadId::from("thr_fresh_setup");
        let scripts = serde_json::json!([{
            "id": "setup",
            "name": "Setup",
            "command": "printf 'setup wrote this\\n' > README.md",
            "icon": "configure",
            "runOnWorktreeCreate": true,
            "async": false,
        }]);
        let host = worktree_thread_host_with_scripts(&f, &wt, "r/fresh-setup", &tid, scripts).await;
        clean_up(&f, &host, &wt, "r/fresh-setup", tid.as_str()).await;

        let failed = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Fresh)
            .await
            .unwrap_err();
        assert_eq!(failed.kind, RestoreErrorKind::VerifyFailed, "{failed:?}");
        host.shutdown().await;
    }

    // #3666 R1 P2: with the local branch gone, a pushed copy that moved on after the cleanup is where
    // the fresh start begins (the snapshot no longer applies there); and a leftover `.git` in a folder
    // git no longer lists does not count as the old worktree, so the snapshot still comes along.
    #[tokio::test]
    async fn start_fresh_follows_a_moved_pushed_branch_and_ignores_a_stale_dot_git() {
        use goat2_contracts::{ThreadId, WorkspaceRestoreMode, WorkspaceRestoredFrom};

        use crate::worktree::restore::restore_thread_workspace;

        let f = fixture().await;
        let wt = worktree(&f, "r/fresh-remote").await;
        std::fs::write(wt.join("README.md"), "edited\n").unwrap();
        let tid = ThreadId::from("thr_fresh_remote");
        let host = worktree_thread_host(&f, &wt, "r/fresh-remote", &tid).await;
        clean_up(&f, &host, &wt, "r/fresh-remote", tid.as_str()).await;
        std::fs::write(f.root.join("pushed.txt"), "pushed later\n").unwrap();
        sh(&f.root, &["add", "pushed.txt"]);
        sh(&f.root, &["commit", "-q", "-m", "pushed later"]);
        sh(
            &f.root,
            &["update-ref", "refs/remotes/origin/r/fresh-remote", "HEAD"],
        );
        sh(&f.root, &["branch", "-D", "r/fresh-remote"]);
        let fresh = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Fresh)
            .await
            .expect("start fresh from the pushed branch");
        assert_ne!(
            fresh.restored_from,
            WorkspaceRestoredFrom::Snapshot,
            "{fresh:?}"
        );
        let new_path = std::path::PathBuf::from(fresh.worktree_path.0.clone());
        assert_eq!(
            std::fs::read_to_string(new_path.join("pushed.txt")).unwrap(),
            "pushed later\n"
        );
        host.shutdown().await;

        let f = fixture().await;
        let wt = worktree(&f, "r/fresh-dotgit").await;
        std::fs::write(wt.join("README.md"), "edited\n").unwrap();
        let tid = ThreadId::from("thr_fresh_dotgit");
        let host = worktree_thread_host(&f, &wt, "r/fresh-dotgit", &tid).await;
        clean_up(&f, &host, &wt, "r/fresh-dotgit", tid.as_str()).await;
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: /nonexistent/goat2-stale\n").unwrap();
        let fresh = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Fresh)
            .await
            .expect("start fresh beside a stale .git");
        assert_eq!(
            fresh.restored_from,
            WorkspaceRestoredFrom::Snapshot,
            "{fresh:?}"
        );
        let new_path = std::path::PathBuf::from(fresh.worktree_path.0.clone());
        assert_eq!(
            std::fs::read_to_string(new_path.join("README.md")).unwrap(),
            "edited\n"
        );
        host.shutdown().await;
    }
    // GOAT 1 #3757 / PR #4032: a removing sweep over many worktrees probes each one about twice (its
    // removal and the recheck under the lease), not the whole repository per candidate.
    #[tokio::test]
    async fn a_removing_sweep_probes_each_worktree_a_bounded_number_of_times() {
        use crate::worktree::inventory::{STATUS_PROBES, host_context};
        use crate::worktree::remove_host::host_cleanup_sweep;

        const N: usize = 8;
        let f = fixture().await;
        let mut paths = Vec::new();
        for i in 0..N {
            paths.push(worktree(&f, &format!("r/sweep-{i}")).await);
        }
        let host = project_host(&f).await;
        let ctx = host_context(&host).unwrap();
        let key = std::fs::canonicalize(&f.root).unwrap();
        STATUS_PROBES.lock().unwrap().remove(&key);

        let swept = host_cleanup_sweep(&host, &ctx, Some(&f.root))
            .await
            .unwrap();
        assert_eq!(swept.removed.len(), N, "{swept:?}");
        assert!(paths.iter().all(|p| !p.exists()));
        let probes = STATUS_PROBES
            .lock()
            .unwrap()
            .get(&key)
            .copied()
            .unwrap_or(0);
        assert!(
            probes <= 2 * N + 2,
            "{probes} git status probes for {N} worktrees (whole-repository scans per candidate)"
        );
        host.shutdown().await;
    }

    // #3666 review P2 (b58f0231f8): a snapshot Restore already brought back is not brought back
    // again by a later fresh start (the person may have thrown those changes away since), and a
    // fresh start that brings one back marks it restored as Restore does.
    #[tokio::test]
    async fn start_fresh_skips_a_snapshot_already_restored_and_marks_the_one_it_uses() {
        use goat2_contracts::{ThreadId, WorkspaceRestoreMode, WorkspaceRestoredFrom};

        use crate::worktree::restore::restore_thread_workspace;

        let f = fixture().await;
        let wt = worktree(&f, "r/fresh-used").await;
        std::fs::write(wt.join("README.md"), "restored once\n").unwrap();
        let tid = ThreadId::from("thr_fresh_used");
        let host = worktree_thread_host(&f, &wt, "r/fresh-used", &tid).await;
        clean_up(&f, &host, &wt, "r/fresh-used", tid.as_str()).await;
        let restored = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Restore)
            .await
            .expect("restore in place");
        assert_eq!(restored.restored_from, WorkspaceRestoredFrom::Snapshot);
        // The person throws the restored edit away, then deletes the folder by hand.
        sh(&wt, &["checkout", "--", "README.md"]);
        std::fs::remove_dir_all(&wt).unwrap();
        let fresh = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Fresh)
            .await
            .expect("fresh start");
        assert_ne!(
            fresh.restored_from,
            WorkspaceRestoredFrom::Snapshot,
            "{fresh:?}"
        );
        host.shutdown().await;

        let f = fixture().await;
        let wt = worktree(&f, "r/fresh-mark").await;
        std::fs::write(wt.join("README.md"), "edited\n").unwrap();
        let tid = ThreadId::from("thr_fresh_mark");
        let host = worktree_thread_host(&f, &wt, "r/fresh-mark", &tid).await;
        clean_up(&f, &host, &wt, "r/fresh-mark", tid.as_str()).await;
        let fresh = restore_thread_workspace(&host, &tid, WorkspaceRestoreMode::Fresh)
            .await
            .expect("fresh start");
        assert_eq!(fresh.restored_from, WorkspaceRestoredFrom::Snapshot);
        let rows = host.forge_state().worktree_snapshots().rows().unwrap();
        assert!(
            rows.iter()
                .filter(|r| r.thread_id == tid.as_str())
                .all(|r| r.restored_at.is_some()),
            "{rows:?}"
        );
        host.shutdown().await;
    }

    // GOAT 1 #3757: the scheduled cleanup plans over many worktrees without a `git status` per
    // worktree; only one its rules reach reads what it needs (commits on no remote, local changes).
    #[tokio::test]
    async fn the_scheduled_plan_probes_no_worktree_status_up_front() {
        use goat2_contracts::{StorageCleanupSettings, WorktreeCleanupRules};

        use crate::worktree::cleanup_run::plan;
        use crate::worktree::inventory::STATUS_PROBES;

        const N: usize = 8;
        let f = fixture().await;
        let mut paths = Vec::new();
        for i in 0..N {
            paths.push(worktree(&f, &format!("r/plan-{i}")).await);
        }
        // One worktree holds a commit no remote or other branch has: it must stay.
        std::fs::write(paths[0].join("only-here.txt"), "only here\n").unwrap();
        sh(&paths[0], &["add", "only-here.txt"]);
        sh(&paths[0], &["commit", "-q", "-m", "only here"]);
        let host = project_host(&f).await;
        let key = std::fs::canonicalize(&f.root).unwrap();
        STATUS_PROBES.lock().unwrap().remove(&key);

        let mut rules = WorktreeCleanupRules::from(&StorageCleanupSettings::default());
        rules.worktree_on_delete = true;
        let later = chrono::Utc::now().timestamp_millis() + 2 * 60 * 60 * 1000;
        let decisions = plan(&host, &rules, later).await.unwrap();
        let removed: Vec<_> = decisions
            .iter()
            .filter(|d| d.remove.is_some())
            .map(|d| std::fs::canonicalize(&d.facts.entry.path).unwrap())
            .collect();
        assert_eq!(removed.len(), N - 1, "{decisions:?}");
        let kept = decisions
            .iter()
            .find(|d| real_path(&d.facts.entry.path) == real_path(&paths[0]))
            .unwrap();
        assert_eq!(kept.keep, "has commits on no remote or other branch");
        let probes = STATUS_PROBES
            .lock()
            .unwrap()
            .get(&key)
            .copied()
            .unwrap_or(0);
        assert_eq!(
            probes, 0,
            "{probes} git status probes to plan {N} worktrees"
        );
        host.shutdown().await;
    }

    // Lane WC A2/R4: planning reads each repository a fixed few times, plus only what a worktree a
    // rule reaches still needs. Eight old worktrees no thread uses (one holding a commit only it
    // has): one `worktree list`, the branch tips and the remote-tracking tips, then one
    // `for-each-ref --contains` for the worktree whose HEAD no branch has as tip. Before lane WC
    // S2 each of the eight read its commits on no remote, the branches containing it and its status.
    #[tokio::test]
    async fn the_plan_reads_each_repository_once() {
        use crate::worktree::cleanup_run::plan;
        use crate::worktree::git::spawn_log;
        use goat2_contracts::{StorageCleanupSettings, WorktreeCleanupRules, WorktreeKeepWhen};

        const N: usize = 8;
        let f = fixture().await;
        let mut paths = Vec::new();
        for i in 0..N {
            paths.push(worktree(&f, &format!("r/count-{i}")).await);
        }
        std::fs::write(paths[0].join("only.txt"), "only in count-0\n").unwrap();
        sh(&paths[0], &["add", "only.txt"]);
        sh(&paths[0], &["commit", "-q", "-m", "only here"]);
        let host = project_host(&f).await;
        let mut rules = WorktreeCleanupRules::from(&StorageCleanupSettings::default());
        rules.worktree_on_delete = true;
        rules.worktree_snapshot_changes = true;
        rules.worktree_keep_when = WorktreeKeepWhen::UncommittedChanges;
        let later = chrono::Utc::now().timestamp_millis() + 2 * 60 * 60 * 1000;
        let root = f._dir.path().to_path_buf();
        let before = spawn_log::under_by(&root).len();
        let decisions = plan(&host, &rules, later).await.unwrap();
        // Only the cleanup's own git (the host's background probes of the project run meanwhile).
        let spent: Vec<_> = spawn_log::under_by(&root)[before..]
            .iter()
            .filter(|(op, _)| {
                ["worktree.inventory", "worktree.remove", "worktree.cleanup"].contains(op)
            })
            .cloned()
            .collect();
        let removed = decisions.iter().filter(|d| d.remove.is_some()).count();
        assert_eq!(removed, N - 1, "{decisions:?}");
        assert!(
            spent.len() <= 4,
            "{} git calls to plan {N} worktrees in one repository: {spent:?}",
            spent.len()
        );
        host.shutdown().await;
    }

    fn real_path(p: &Path) -> PathBuf {
        std::fs::canonicalize(p).unwrap()
    }

    /// A Host with the fixture's repository as its one project and no threads.
    async fn project_host(f: &Fixture) -> crate::core::Host {
        project_host_with(f, |_| {}).await
    }

    /// [project_host] with its options changed first.
    pub(in crate::worktree) async fn project_host_with(
        f: &Fixture,
        tweak: impl FnOnce(&mut crate::core::HostOptions),
    ) -> crate::core::Host {
        use goat2_contracts::{ProjectId, ProjectText};

        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::projects::{ProjectCreate, Projects, ProjectsOptions};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;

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
        let mut opts = HostOptions::new(
            f.data.clone(),
            1,
            "token".into(),
            f.root.display().to_string(),
        )
        .with_worktree_runtime(std::sync::Arc::new(crate::WorktreeRuntimeDispatch));
        tweak(&mut opts);
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(&f.data).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        host
    }

    /// A Host with these repositories as its projects and no threads.
    async fn projects_host(data: &Path, roots: &[PathBuf]) -> crate::core::Host {
        use goat2_contracts::{ProjectId, ProjectText};

        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::projects::{ProjectCreate, Projects, ProjectsOptions};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;

        let projects = Projects::open(ProjectsOptions::for_data_dir(data)).unwrap();
        for (i, root) in roots.iter().enumerate() {
            projects
                .create(ProjectCreate {
                    project_id: ProjectId::new(format!("proj{i}")),
                    title: ProjectText::parse(&format!("proj{i}")).unwrap(),
                    workspace_root: root.display().to_string(),
                    create_workspace_root_if_missing: false,
                    scripts: None,
                    key: None,
                })
                .unwrap();
        }
        drop(projects);
        let (store, _) = LaneAStore::open(data).unwrap();
        let opts = HostOptions::new(
            data.to_path_buf(),
            1,
            "token".into(),
            roots[0].display().to_string(),
        )
        .with_worktree_runtime(std::sync::Arc::new(crate::WorktreeRuntimeDispatch));
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(data).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        host
    }

    // Lane WC A1/A2 (PRD docs/design/worktree-cleanup-async.md): 150 worktrees in 3 repositories, a
    // preview run, then a background confirm: the answer time, every git process each run starts
    // (by subcommand), and the removed/kept sets, for the before/after comparison in the devlog.
    #[tokio::test]
    #[ignore = "measurement for lane WC A1/A2 (150 worktrees under ~/.cache/goat2/scratch/wc/a1); run by hand with --ignored --nocapture"]
    async fn cleanup_measure_150_worktrees_in_3_repositories() {
        use crate::worktree::git::spawn_log;
        use goat2_contracts::storage_cleanup::StorageCleanupRunState;

        let base = PathBuf::from(std::env::var("HOME").unwrap()).join(".cache/goat2/scratch/wc/a1");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let data = base.join("data");
        let git = Git::default();
        let mut roots = Vec::new();
        for r in 0..3 {
            let root = repo(&base, &format!("repo{r}"));
            for i in 0..50 {
                let (_l, sink) = collect();
                let c = create_worktree(&git, &input(&root, &data, &format!("wc/r{r}-{i}")), &sink)
                    .await
                    .unwrap();
                release_worktree(&git, &root, &c).await;
                let wt = c.path;
                match i % 10 {
                    // A commit only this worktree has: kept.
                    0 => {
                        // Unique content: identical commits made in the same second would share one
                        // commit and save each other.
                        std::fs::write(wt.join("local.txt"), format!("only in r{r}-{i}\n"))
                            .unwrap();
                        sh(&wt, &["add", "local.txt"]);
                        sh(&wt, &["commit", "-q", "-m", "only here"]);
                    }
                    // Uncommitted changes: snapshot first, or kept when snapshots are off.
                    1 => std::fs::write(wt.join("README.md"), "edited\n").unwrap(),
                    _ => {}
                }
                // Every tenth worktree is fresh (made less than an hour ago): kept without git.
                if i % 10 != 2 {
                    age_worktree(&wt);
                }
            }
            roots.push(root);
        }
        let host = projects_host(&data, &roots).await;
        cleanup_rules(&host, true);
        let spawns = || spawn_log::under(&base);
        let at_start = spawns().len();
        let first = cleanup_command(
            &host,
            serde_json::json!({"type": "run_storage_cleanup", "reqId": "m-1", "clientRequestId": "m-1"}),
        )
        .await
        .storage_cleanup_report
        .expect("the preview run's report");
        let preview = first.worktree_preview.clone().expect("a preview");
        let after_preview = spawns();
        let asked = std::time::Instant::now();
        let value = cleanup_command(&host, confirm("m-confirm", &preview.id.0, true)).await;
        let answered = asked.elapsed();
        let id = value
            .storage_cleanup_run
            .expect("the accepted run")
            .run_id
            .0;
        let ran = std::time::Instant::now();
        // A run over 150 worktrees outlasts eventually_true's 30 s: wait up to 10 minutes.
        while !host
            .forge_state()
            .storage_cleanup()
            .ended_run(&id)
            .is_some_and(|r| r.state == StorageCleanupRunState::Finished)
        {
            assert!(
                ran.elapsed() < std::time::Duration::from_secs(600),
                "the run did not end"
            );
            // discipline-allow: test-fixed-sleep polls a by-hand measurement for its run's end; no deadline is under test
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let run_time = ran.elapsed();
        let after_run = spawns();
        let report = host.forge_state().storage_cleanup().latest().unwrap();
        let by_sub = |list: &[String]| {
            let mut m = std::collections::BTreeMap::<String, usize>::new();
            for s in list {
                *m.entry(s.clone()).or_default() += 1;
            }
            m
        };
        let mut removed: Vec<String> = report
            .entries
            .iter()
            .filter(|e| {
                e.outcome == goat2_contracts::storage_cleanup::StorageCleanupOutcome::Removed
            })
            .filter_map(|e| {
                e.path
                    .as_ref()
                    .map(|p| p.0.rsplit('/').next().unwrap_or("").to_string())
            })
            .collect();
        removed.sort();
        let mut kept: Vec<String> = report
            .entries
            .iter()
            .filter(|e| {
                e.outcome != goat2_contracts::storage_cleanup::StorageCleanupOutcome::Removed
            })
            .map(|e| e.reason.0.clone())
            .collect();
        kept.sort();
        println!("A1 answer {answered:?}; confirmed run {run_time:?}");
        println!(
            "A2 preview run: {} git ({:?})",
            after_preview.len() - at_start,
            by_sub(&after_preview[at_start..])
        );
        println!(
            "A2 confirmed run: {} git ({:?})",
            after_run.len() - after_preview.len(),
            by_sub(&after_run[after_preview.len()..])
        );
        println!(
            "counts {:?}; omitted {}",
            report.counts, report.omitted_count
        );
        println!("removed ({}): {}", removed.len(), removed.join(" "));
        let mut reasons = std::collections::BTreeMap::<String, usize>::new();
        for k in &kept {
            *reasons.entry(k.clone()).or_default() += 1;
        }
        println!("kept/failed reasons: {reasons:?}");
        host.shutdown().await;
    }

    // ---- A thread's start restores its missing worktree (goat2_resend_missing_worktree_mcp S1) ----

    // ---- Lane WC: cleanup answers at once, one run at a time, with progress ----

    /// Sets `path` and everything under it to an mtime far in the past.
    fn age_tree(path: &Path) {
        let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_735_689_600);
        let meta = std::fs::symlink_metadata(path).unwrap();
        if meta.file_type().is_symlink() {
            return;
        }
        if meta.is_dir() {
            for entry in std::fs::read_dir(path).unwrap() {
                age_tree(&entry.unwrap().path());
            }
        }
        std::fs::File::open(path)
            .and_then(|f| f.set_modified(at))
            .unwrap_or_else(|e| panic!("set mtime of {}: {e}", path.display()));
    }

    /// A worktree no thread used for a long time: the folder and its Git admin files are old.
    fn age_worktree(wt: &Path) {
        let text = std::fs::read_to_string(wt.join(".git")).unwrap();
        let admin = wt.join(text.trim().strip_prefix("gitdir:").unwrap().trim());
        age_tree(&admin);
        age_tree(wt);
    }

    /// Worktree cleanup on with "no thread uses it" as its one rule, preview as given.
    fn cleanup_rules(host: &crate::core::Host, preview: bool) {
        use goat2_contracts::storage_cleanup::{WorktreeCleanup, WorktreeCleanupRules};
        let _ = host.settings_store().update(|s| {
            let mut rules = WorktreeCleanupRules::from(&s.storage_cleanup);
            rules.worktree_on_delete = true;
            s.worktree_cleanup = Some(WorktreeCleanup::Custom { rules });
            s.storage_cleanup.worktree_cleanup_preview = preview;
        });
        let settings = host.settings_store().get();
        assert!(
            crate::worktree::cleanup_run::rules(&settings).is_some_and(|r| r.worktree_on_delete)
        );
        assert_eq!(settings.storage_cleanup.worktree_cleanup_preview, preview);
    }

    async fn cleanup_command(
        host: &crate::core::Host,
        frame: serde_json::Value,
    ) -> goat2_contracts::CommandValue {
        use crate::api::WsHost;
        host.command(serde_json::from_value(frame).unwrap())
            .await
            .expect("cleanup command")
    }

    fn confirm(key: &str, preview_id: &str, background: bool) -> serde_json::Value {
        let mut frame = serde_json::json!({"type": "respond_worktree_cleanup_preview", "reqId": key,
            "clientRequestId": key, "previewId": preview_id, "response": "confirm"});
        if background {
            frame["background"] = true.into();
        }
        frame
    }

    fn passes(f: &Fixture) -> usize {
        crate::worktree::cleanup_run::PASSES
            .lock()
            .unwrap()
            .get(&f.data)
            .copied()
            .unwrap_or(0)
    }

    // A normal GOAT checkout schedules a deferred index refresh. It can replace the
    // backdated index during preview or confirmation, making the worktree fresh again.
    fn old_worktree(f: &Fixture, name: &str) -> PathBuf {
        let dir = f.data.join("worktrees").join("project");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        sh(
            &f.root,
            &["worktree", "add", "-q", "-b", name, &path.to_string_lossy()],
        );
        age_worktree(&path);
        path.canonicalize().unwrap()
    }

    /// Two old worktrees no thread uses, cleanup with preview on, and the first run's preview.
    async fn previewed(
        name: &str,
    ) -> (
        Fixture,
        [PathBuf; 2],
        crate::core::Host,
        goat2_contracts::storage_cleanup::StorageCleanupReport,
    ) {
        let f = fixture().await;
        let a = old_worktree(&f, &format!("{name}-a"));
        let b = old_worktree(&f, &format!("{name}-b"));
        let host = project_host(&f).await;
        cleanup_rules(&host, true);
        let first = cleanup_command(
            &host,
            serde_json::json!({"type": "run_storage_cleanup", "reqId": "wc-first", "clientRequestId": "wc-first"}),
        )
        .await
        .storage_cleanup_report
        .map(|report| *report)
        .expect("the first run's report");
        let preview = first.worktree_preview.clone().expect("a first-run preview");
        assert_eq!(preview.planned_count, 2, "{first:?}");
        assert!(a.exists() && b.exists());
        (f, [a, b], host, first)
    }

    // PRD A3 on the old wire (no `background`): five confirms while a pass runs make one run and
    // all five answer with its report. At the base each repeated confirm ran a whole run of its own
    // after the one before, so four answers had other reports (nothing left to remove).
    #[tokio::test]
    async fn five_confirms_while_a_pass_runs_join_one_run() {
        let (f, [a, b], host, first) = previewed("wc-join").await;
        let preview = first.worktree_preview.unwrap();
        let held = host
            .forge_state()
            .storage_cleanup()
            .run_lock()
            .lock_owned()
            .await;
        let mut answers = Vec::new();
        for i in 0..5 {
            let host = host.clone();
            let frame = confirm(&format!("wc-join-{i}"), &preview.id.0, false);
            answers.push(tokio::spawn(
                async move { cleanup_command(&host, frame).await },
            ));
        }
        eventually_true("all five confirms reached the run", || {
            crate::worktree::cleanup_run::RESPONSES
                .lock()
                .unwrap()
                .get(&f.data)
                .copied()
                == Some(5)
        })
        .await;
        drop(held);
        let mut reports = Vec::new();
        for answer in answers {
            reports.push(
                answer
                    .await
                    .unwrap()
                    .storage_cleanup_report
                    .expect("the run's report"),
            );
        }
        for r in &reports {
            assert_eq!(r.counts.removed, 2, "{reports:#?}");
            assert_eq!(r.started_at, reports[0].started_at, "{reports:#?}");
        }
        assert!(!a.exists() && !b.exists());
        host.shutdown().await;
    }

    // PRD A1/A3/A4 (R1-R3): background confirms answer while the pass waits, all with one run id
    // and the latest finished report; progress follows to a finished state whose counts are the
    // run's report's; confirms before the pass gated need no second pass.
    #[tokio::test]
    async fn background_confirms_answer_at_once_and_progress_ends_with_the_report() {
        use goat2_contracts::storage_cleanup::StorageCleanupRunState;

        let (f, [a, b], host, first) = previewed("wc-bg").await;
        let preview = first.worktree_preview.clone().unwrap();
        let mut feed = host.forge_state().storage_cleanup().watch_run();
        let started_before = host.forge_state().storage_cleanup().runs_started();
        let held = host
            .forge_state()
            .storage_cleanup()
            .run_lock()
            .lock_owned()
            .await;
        let mut ids = std::collections::HashSet::new();
        for i in 0..5 {
            let asked = std::time::Instant::now();
            let value = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                cleanup_command(&host, confirm(&format!("wc-bg-{i}"), &preview.id.0, true)),
            )
            .await
            .expect("answered while the pass waits");
            let answered = asked.elapsed();
            assert!(
                answered < std::time::Duration::from_secs(1),
                "answer {i} took {answered:?}"
            );
            let run = value.storage_cleanup_run.expect("the accepted run");
            assert_eq!(run.state, StorageCleanupRunState::Running, "{run:?}");
            ids.insert(run.run_id.0.clone());
            assert_eq!(
                value.storage_cleanup_report.map(|r| r.started_at),
                Some(first.started_at.clone()),
                "the latest finished report"
            );
        }
        assert_eq!(ids.len(), 1, "{ids:?}");
        let id = ids.into_iter().next().unwrap();
        assert_eq!(
            host.forge_state().storage_cleanup().runs_started(),
            started_before + 1
        );
        drop(held);
        let mut states = Vec::new();
        let mut seen = 0;
        'feed: loop {
            let pending = feed.borrow_and_update().since(seen);
            for (seq, run) in pending {
                seen = seq;
                if run.run_id.0 != id {
                    continue;
                }
                states.push((*run).clone());
                if run.state == StorageCleanupRunState::Finished {
                    break 'feed;
                }
            }
            tokio::time::timeout(std::time::Duration::from_secs(60), feed.changed())
                .await
                .expect("the run ends")
                .unwrap();
        }
        let end = states.last().unwrap();
        let report = host.forge_state().storage_cleanup().latest().unwrap();
        assert_eq!(report.counts.removed, 2, "{report:?}");
        assert!(report.worktree_preview.is_none(), "{report:?}");
        assert_eq!(end.counts, report.counts, "{states:#?}");
        assert!(end.error.is_none() && end.finished_at.is_some(), "{end:?}");
        assert_eq!((end.checked, end.total), (2, 2), "{states:#?}");
        assert!(
            states.iter().all(|s| s.checked <= s.total || s.total == 0),
            "{states:#?}"
        );
        assert!(
            states.windows(2).all(|w| w[0].checked <= w[1].checked),
            "{states:#?}"
        );
        assert!(!a.exists() && !b.exists());
        assert_eq!(passes(&f), 2, "the preview run and one pass");
        assert!(host.forge_state().storage_cleanup().active_run().is_none());
        host.shutdown().await;
    }

    // R2 + plan review: a confirm that lands after a pass read the (unconfirmed) preview joins that
    // run and gets one more pass, which removes; nothing is lost and no second run starts.
    #[tokio::test]
    async fn a_confirm_after_the_gate_gets_one_more_pass_of_the_same_run() {
        use crate::worktree::cleanup_run::{AFTER_GATE, run};
        use goat2_contracts::storage_cleanup::StorageCleanupTrigger;

        let (f, [a, b], host, first) = previewed("wc-late").await;
        let preview = first.worktree_preview.unwrap();
        let reached = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        AFTER_GATE
            .lock()
            .unwrap()
            .insert(f.data.clone(), (reached.clone(), release.clone()));
        let auto = {
            let host = host.clone();
            tokio::spawn(async move { run(&host, StorageCleanupTrigger::Automatic).await })
        };
        tokio::time::timeout(std::time::Duration::from_secs(60), reached.notified())
            .await
            .expect("the automatic pass gated");
        let active = host
            .forge_state()
            .storage_cleanup()
            .active_run()
            .expect("a run");
        let value = cleanup_command(&host, confirm("wc-late", &preview.id.0, true)).await;
        assert_eq!(value.storage_cleanup_run.unwrap().run_id.0, active);
        assert!(host.forge_state().storage_cleanup().follow_up_pending());
        release.notify_one();
        let report = auto.await.unwrap().expect("the run's report");
        assert_eq!(report.counts.removed, 2, "{report:?}");
        assert!(report.worktree_preview.is_none(), "{report:?}");
        assert_eq!(report.trigger, StorageCleanupTrigger::Manual, "{report:?}");
        assert!(!a.exists() && !b.exists());
        assert_eq!(
            passes(&f),
            3,
            "the preview run, the gated pass and its follow-up"
        );
        host.shutdown().await;
    }

    // Preview starvation fix: matured worktrees clean up even when a new worktree joins the
    // planned set; the newly added worktree stays kept with `planned = Some(true)` and its own
    // preview, removed paths are retired from the preview file, and turning cleanup off clears it.
    #[tokio::test]
    async fn matured_worktrees_clean_up_while_newly_added_worktree_waits_in_preview() {
        use crate::worktree::cleanup_run::{
            DAY_MS, HOUR_MS, now_ms, preview_file, read_preview, write_preview,
        };
        use goat2_contracts::storage_cleanup::StorageCleanupOutcome;

        let f = fixture().await;
        let a = old_worktree(&f, "wc-starve-a");
        let b = old_worktree(&f, "wc-starve-b");
        let host = project_host(&f).await;
        cleanup_rules(&host, true);

        let first = cleanup_command(
            &host,
            serde_json::json!({
                "type": "run_storage_cleanup",
                "reqId": "wc-starve-1",
                "clientRequestId": "wc-starve-1"
            }),
        )
        .await
        .storage_cleanup_report
        .expect("first cleanup report");
        let p0 = first.worktree_preview.expect("first-run preview");
        assert_eq!(p0.planned_count, 2);
        assert!(a.exists() && b.exists());

        // Simulate a and b having been seen 25 hours ago.
        let mut state = read_preview(&f.data).expect("saved preview");
        let past = now_ms() - DAY_MS - HOUR_MS;
        state.started_at = past;
        state.seen_at = Some(past);
        for entry in state.entries.values_mut() {
            entry.started_at = past;
            entry.seen_at = Some(past);
        }
        write_preview(&f.data, &state).unwrap();

        // Add a 3rd aged worktree that has never been previewed yet.
        let c = old_worktree(&f, "wc-starve-c");

        // Running cleanup must remove matured [a, b] while keeping unseen [c] in preview.
        let report = cleanup_command(
            &host,
            serde_json::json!({
                "type": "run_storage_cleanup",
                "reqId": "wc-starve-2",
                "clientRequestId": "wc-starve-2"
            }),
        )
        .await
        .storage_cleanup_report
        .expect("second cleanup report");

        assert_eq!(report.counts.removed, 2, "{report:?}");
        assert!(!a.exists() && !b.exists(), "matured worktrees removed");
        assert!(c.exists(), "unseen new worktree kept for preview");
        let remaining = report
            .worktree_preview
            .as_ref()
            .expect("preview remains for unseen worktree c");
        assert_eq!(remaining.planned_count, 1, "{report:?}");
        assert!(remaining.seen_at.is_none(), "{remaining:?}");
        let c_entry = report
            .entries
            .iter()
            .find(|e| e.path.as_ref().map(|p| p.0.as_str()) == Some(&*c.to_string_lossy()))
            .expect("report entry for c");
        assert_eq!(c_entry.outcome, StorageCleanupOutcome::Kept);
        assert_eq!(c_entry.planned, Some(true));

        // Retired paths a and b must be gone from worktree-cleanup-preview.json; only c remains.
        let after = read_preview(&f.data).expect("preview file for c");
        assert_eq!(after.entries.len(), 1, "{after:?}");
        assert!(after.entries.contains_key(&*c.to_string_lossy()));

        // Turning worktree cleanup off clears worktree-cleanup-preview.json.
        cleanup_command(
            &host,
            serde_json::json!({
                "type": "update_settings",
                "reqId": "wc-starve-off",
                "clientRequestId": "wc-starve-off",
                "worktreeCleanup": { "mode": "off" }
            }),
        )
        .await;
        assert!(
            !preview_file(&f.data).exists(),
            "disabling worktree cleanup must clear saved preview state"
        );
        host.shutdown().await;
    }

    // Code review R1 P1: a run whose task is aborted before it first ran (host shutdown right after
    // the start) still ends: the slot is free, its state says it stopped, a waiter gets an error, and
    // the next run starts.
    #[tokio::test]
    async fn a_run_aborted_before_it_ran_still_ends_and_frees_the_slot() {
        use crate::worktree::cleanup_run::{accept, run};
        use crate::worktree::storage::WhenActive;
        use goat2_contracts::storage_cleanup::{StorageCleanupRunState, StorageCleanupTrigger};

        let f = fixture().await;
        let host = project_host(&f).await;
        cleanup_rules(&host, false);
        let from = host.tracked_tasks();
        let (started, done) =
            accept(&host, StorageCleanupTrigger::Manual, WhenActive::Join(None)).expect("a run");
        host.abort_tracked_since(from);
        let mut done = done;
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                if let Some(outcome) = done.borrow_and_update().clone() {
                    return Some(outcome);
                }
                if done.changed().await.is_err() {
                    return done.borrow().clone();
                }
            }
        })
        .await
        .expect("the waiter hears the end");
        assert!(!matches!(outcome, Some(Ok(_))), "{outcome:?}");
        assert!(host.forge_state().storage_cleanup().active_run().is_none());
        let ended = host
            .forge_state()
            .storage_cleanup()
            .ended_run(&started.run_id.0)
            .expect("its end is published");
        assert_eq!(ended.state, StorageCleanupRunState::Finished, "{ended:?}");
        assert!(ended.error.is_some(), "{ended:?}");
        let next = run(&host, StorageCleanupTrigger::Manual)
            .await
            .expect("the next run");
        assert_eq!(next.trigger, StorageCleanupTrigger::Manual);
        host.shutdown().await;
    }

    // PRD A5 / R7: a thread that turns live after the plan read it keeps its worktree: the check right
    // before each move reads the live threads again.
    #[tokio::test]
    async fn a_thread_that_turns_live_mid_run_keeps_its_worktree() {
        use crate::worktree::cleanup_run::{AFTER_GATE, run};
        use goat2_contracts::storage_cleanup::{
            StorageCleanupOutcome, StorageCleanupTrigger, WorktreeCleanup, WorktreeCleanupRules,
        };

        let f = fixture().await;
        let wt = worktree(&f, "r/wc-live").await;
        let tid = goat2_contracts::ThreadId::from("thr_wc_live");
        let host = worktree_thread_host(&f, &wt, "r/wc-live", &tid).await;
        // A newer worktree no thread uses ranks first, so the thread's is beyond the most recent one.
        let _newer = worktree(&f, "r/wc-live-newer").await;
        let _ = host.settings_store().update(|s| {
            let mut rules = WorktreeCleanupRules::from(&s.storage_cleanup);
            rules.worktree_keep_recent = Some(1);
            s.worktree_cleanup = Some(WorktreeCleanup::Custom { rules });
            s.storage_cleanup.worktree_cleanup_preview = false;
        });
        let reached = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        AFTER_GATE.lock().unwrap().insert(
            host.options().data_dir.clone(),
            (reached.clone(), release.clone()),
        );
        let run_task = {
            let host = host.clone();
            tokio::spawn(async move { run(&host, StorageCleanupTrigger::Manual).await })
        };
        tokio::time::timeout(std::time::Duration::from_secs(60), reached.notified())
            .await
            .expect("the pass planned and gated");
        host.runtime_table()
            .lock()
            .unwrap()
            .entry(tid.clone())
            .or_default()
            .session_alive = true;
        release.notify_one();
        let report = run_task.await.unwrap().expect("the run's report");
        let entry = report
            .entries
            .iter()
            .find(|e| e.thread_id.as_ref() == Some(&tid))
            .unwrap_or_else(|| panic!("{report:?}"));
        assert_eq!(entry.outcome, StorageCleanupOutcome::Kept, "{report:?}");
        assert_eq!(entry.reason.0, "a thread started using it", "{report:?}");
        assert!(wt.exists());
        host.shutdown().await;
    }

    // G2/R2: a scheduled tick while a run is active starts nothing; a sweep request (a thread was
    // deleted) asks the active run for one more pass instead of queueing another run.
    #[tokio::test]
    async fn a_tick_during_a_run_is_skipped_and_a_sweep_request_adds_one_pass() {
        use goat2_contracts::storage_cleanup::StorageCleanupRunState;

        let f = fixture().await;
        // A fresh worktree: kept by every pass, so the run's total counts its passes.
        let _fresh = worktree(&f, "r/wc-tick").await;
        let host = project_host_with(&f, |o| {
            o.storage_cleanup_sweep = Some(std::time::Duration::from_millis(40));
        })
        .await;
        let held = host
            .forge_state()
            .storage_cleanup()
            .run_lock()
            .lock_owned()
            .await;
        cleanup_rules(&host, false);
        eventually_true("a scheduled run started", || {
            host.forge_state().storage_cleanup().active_run().is_some()
        })
        .await;
        let id = host.forge_state().storage_cleanup().active_run().unwrap();
        let started = host.forge_state().storage_cleanup().runs_started();
        // discipline-allow: test-fixed-sleep negative check: ten 40 ms ticks pass and must start nothing; no event marks a skipped tick
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        assert_eq!(
            host.forge_state().storage_cleanup().runs_started(),
            started,
            "ticks start nothing"
        );
        assert!(!host.forge_state().storage_cleanup().follow_up_pending());
        host.forge_state().storage_cleanup().request_sweep();
        eventually_true("the sweep request reached the run", || {
            host.forge_state().storage_cleanup().follow_up_pending()
        })
        .await;
        drop(held);
        let ended = || {
            crate::worktree::cleanup_run::FINISHED
                .lock()
                .unwrap()
                .get(&f.data)
                .and_then(|runs| runs.iter().find(|r| r.run_id.0 == id).cloned())
        };
        eventually_true("the run ended", || ended().is_some()).await;
        let end = ended().unwrap();
        assert_eq!(end.state, StorageCleanupRunState::Finished, "{end:?}");
        assert_eq!(
            (end.checked, end.total),
            (2, 2),
            "two passes over one worktree: {end:?}"
        );
        assert_eq!(end.counts.kept, 1, "{end:?}");
        host.shutdown().await;
    }

    pub(in crate::worktree) async fn eventually_true(what: &str, f: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !f() {
            assert!(std::time::Instant::now() < deadline, "timed out: {what}");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    pub(in crate::worktree) async fn send_to(
        host: &crate::core::Host,
        tid: &goat2_contracts::ThreadId,
        key: &str,
    ) {
        use crate::api::WsHost;
        host.command(goat2_contracts::ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: tid.clone(),
            text: "continue".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    }

    fn notices(host: &crate::core::Host, tid: &goat2_contracts::ThreadId) -> Vec<String> {
        host.store()
            .read_after(tid, 0)
            .unwrap()
            .into_iter()
            .filter_map(|line| match line.event {
                goat2_contracts::LogEvent::UserNotified(n) => Some(n.text),
                _ => None,
            })
            .collect()
    }

    const SPAWN_FAILED: &str = "spawn codex: the working folder cannot be used on this machine: No such file or directory (os error 2)";

    fn failing_fake() -> Arc<crate::engine::fake::FakeEngine> {
        use crate::engine::fake::{FakeEngine, FakeScript};
        Arc::new(FakeEngine::new(FakeScript {
            fail_start: Some(SPAWN_FAILED.into()),
            ..FakeScript::default()
        }))
    }

    fn open_hold(
        host: &crate::core::Host,
        tid: &goat2_contracts::ThreadId,
    ) -> Option<goat2_contracts::RequestOpened> {
        host.store()
            .fold(tid)
            .unwrap()
            .open_requests
            .into_iter()
            .find(|r| r.kind == goat2_contracts::RequestKind::Resend)
    }

    /// The person's Resend on the open Retry or drop.
    async fn resend(host: &crate::core::Host, tid: &goat2_contracts::ThreadId, key: &str) {
        use crate::api::WsHost;
        let hold = open_hold(host, tid).expect("an open Retry or drop");
        host.command(goat2_contracts::ClientFrame::ResolveRequest {
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: tid.clone(),
            request_id: hold.request_id,
            outcome: goat2_contracts::RequestOutcome::Resend,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    }

    fn runs_started(host: &crate::core::Host, tid: &goat2_contracts::ThreadId) -> usize {
        host.store()
            .read_after(tid, 0)
            .unwrap()
            .into_iter()
            .filter(|line| matches!(line.event, goat2_contracts::LogEvent::RunStarted(_)))
            .count()
    }

    fn started_in(
        fake: &crate::engine::fake::FakeEngine,
        tid: &goat2_contracts::ThreadId,
        wt: &Path,
    ) -> bool {
        fake.start_cwds()
            .iter()
            .any(|(t, cwd, _)| t == tid && Path::new(cwd) == wt)
    }

    /// A lane sweep removed the worktree (git worktree remove) while a message waited behind Retry
    /// or drop: the person's Resend recreates it at its recorded path from the thread's branch, says so in the
    /// thread in GOAT 1's words, and the engine starts there (GOAT 1 prepareTurnWorkspace.ts:27-86).
    #[tokio::test]
    async fn a_resend_restores_a_removed_worktree_from_its_branch_and_runs_there() {
        use crate::engine::fake::FakeScript;
        use goat2_contracts::ThreadId;

        let f = fixture().await;
        let branch = "r/start-branch";
        let wt = worktree(&f, branch).await;
        std::fs::write(wt.join("kept.txt"), "committed\n").unwrap();
        sh(&wt, &["add", "kept.txt"]);
        sh(&wt, &["commit", "-q", "-m", "work"]);
        let tid = ThreadId::from("thr_start_branch");
        let fake = failing_fake();
        let host = worktree_thread_host_with_engine(
            &f,
            &wt,
            branch,
            &tid,
            serde_json::Value::Null,
            fake.clone(),
        )
        .await;
        // The message is queued and its engine cannot start: Retry or drop, which says why (#6947).
        send_to(&host, &tid, "queued").await;
        eventually_true("Retry or drop opens", || open_hold(&host, &tid).is_some()).await;
        assert_eq!(
            open_hold(&host, &tid).unwrap().context,
            Some(format!("engine start failed: {SPAWN_FAILED}"))
        );
        // The lane ends and its sweep removes the worktree; the branch stays.
        sh(
            &f.root,
            &["worktree", "remove", "--force", wt.to_str().unwrap()],
        );
        assert!(!wt.exists());
        fake.set_script(FakeScript::default());

        resend(&host, &tid, "resend-after-sweep").await;
        eventually_true("the engine starts in the restored worktree", || {
            started_in(&fake, &tid, &wt)
        })
        .await;
        assert_eq!(sh(&wt, &["branch", "--show-current"]), branch);
        assert_eq!(
            std::fs::read_to_string(wt.join("kept.txt")).unwrap(),
            "committed\n"
        );
        // The restored checkout is GOAT's again (H2 ownership record).
        #[cfg(unix)]
        assert!(
            crate::worktree::managed_record::load(&f.data)
                .unwrap()
                .iter()
                .any(|r| crate::worktree::managed_record::owns(r, &wt)),
            "the restored worktree is recorded as GOAT's"
        );
        assert_eq!(
            notices(&host, &tid),
            vec![format!(
                "Recreated the worktree from branch {branch}. Changes that were never committed are not in it."
            )]
        );
        assert!(open_hold(&host, &tid).is_none(), "no second Retry or drop");
        host.shutdown().await;
    }

    /// The branch is gone too (deleted after the sweep) and there is no remote: the worktree is
    /// started again from the project's base at the recorded path, under the same branch name, and
    /// the thread says so (GOAT 1 RecreateWorktree.ts base fallback, worktreeRetention.ts:138-141).
    #[tokio::test]
    async fn a_resend_restores_from_the_base_when_the_branch_is_gone_and_says_so() {
        use crate::engine::fake::FakeScript;
        use goat2_contracts::ThreadId;

        let f = fixture().await;
        let branch = "r/start-base";
        let wt = worktree(&f, branch).await;
        let tid = ThreadId::from("thr_start_base");
        let fake = failing_fake();
        let host = worktree_thread_host_with_engine(
            &f,
            &wt,
            branch,
            &tid,
            serde_json::Value::Null,
            fake.clone(),
        )
        .await;
        send_to(&host, &tid, "queued").await;
        eventually_true("Retry or drop opens", || open_hold(&host, &tid).is_some()).await;
        sh(
            &f.root,
            &["worktree", "remove", "--force", wt.to_str().unwrap()],
        );
        sh(&f.root, &["branch", "-D", branch]);
        fake.set_script(FakeScript::default());

        resend(&host, &tid, "resend-branch-gone").await;
        eventually_true(
            "the engine starts in the worktree started from the base",
            || started_in(&fake, &tid, &wt),
        )
        .await;
        assert_eq!(sh(&wt, &["branch", "--show-current"]), branch);
        assert_eq!(
            notices(&host, &tid),
            vec![format!(
                "Branch {branch} no longer existed, so GOAT started it again from the project's base. Its earlier commits and changes are not in this worktree."
            )]
        );
        host.shutdown().await;
    }

    /// A worktree outside the managed worktrees folder is never recreated: the start goes ahead,
    /// the engine cannot start there, and the person's Retry or drop says why. It is not retried
    /// in a loop.
    #[tokio::test]
    async fn an_unmanaged_missing_worktree_keeps_retry_or_drop_and_says_why() {
        use goat2_contracts::ThreadId;

        let f = fixture().await;
        let outside = f.root.parent().unwrap().join("elsewhere").join("wt");
        sh(
            &f.root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "r/outside",
                outside.to_str().unwrap(),
            ],
        );
        let tid = ThreadId::from("thr_start_unmanaged");
        let fake = failing_fake();
        let host = worktree_thread_host_with_engine(
            &f,
            &outside,
            "r/outside",
            &tid,
            serde_json::Value::Null,
            fake.clone(),
        )
        .await;
        send_to(&host, &tid, "queued").await;
        eventually_true("Retry or drop opens", || open_hold(&host, &tid).is_some()).await;
        sh(
            &f.root,
            &["worktree", "remove", "--force", outside.to_str().unwrap()],
        );
        // An engine that could start now: the failed restore must still never start it.
        fake.set_script(crate::engine::fake::FakeScript::default());
        let starts = fake.start_cwds().len();

        // Resend: the restore refuses (not in the managed folder), the start fails without
        // starting the engine (GOAT 1 prepareTurnWorkspace.ts:78-83), and the new Retry or drop
        // says why.
        resend(&host, &tid, "resend-unmanaged").await;
        eventually_true("a second Retry or drop opens", || {
            runs_started(&host, &tid) == 2 && open_hold(&host, &tid).is_some()
        })
        .await;
        let hold = open_hold(&host, &tid).unwrap();
        assert_eq!(hold.summary, "The engine could not start. Retry or drop?");
        let context = hold.context.unwrap_or_default();
        assert!(
            context.starts_with("GOAT could not restore the missing worktree: GOAT only restores worktrees in its worktrees folder")
                && context.contains(&outside.display().to_string()),
            "{context}"
        );
        let reason = host
            .store()
            .read_after(&tid, 0)
            .unwrap()
            .into_iter()
            .filter_map(|line| match line.event {
                goat2_contracts::LogEvent::RunFinished(done) => done.reason,
                _ => None,
            })
            .next_back()
            .unwrap();
        assert!(
            reason.starts_with(
                "the engine was not started; the missing worktree could not be restored: GOAT only restores worktrees"
            ),
            "{reason}"
        );
        assert!(
            !outside.exists(),
            "nothing was created outside the managed folder"
        );
        assert_eq!(
            fake.start_cwds().len(),
            starts,
            "the engine was never started"
        );
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(runs_started(&host, &tid), 2, "not retried in a loop");
        host.shutdown().await;
    }

    /// Review r1 P1: a warm engine session from before the worktree was removed never takes the
    /// next turn when the restore fails: the session stops, the new start cannot run in the missing
    /// folder, and the person gets Retry or drop with the reason.
    #[tokio::test]
    async fn a_failed_restore_never_runs_the_next_turn_in_the_old_session() {
        use crate::engine::fake::{FakeEngine, FakeScript};
        use goat2_contracts::ThreadId;

        let f = fixture().await;
        let outside = f.root.parent().unwrap().join("elsewhere").join("warm");
        sh(
            &f.root,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "r/warm",
                outside.to_str().unwrap(),
            ],
        );
        let tid = ThreadId::from("thr_warm_session");
        let fake = Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        }));
        let host = worktree_thread_host_with_engine(
            &f,
            &outside,
            "r/warm",
            &tid,
            serde_json::Value::Null,
            fake.clone(),
        )
        .await;
        send_to(&host, &tid, "first").await;
        eventually_true("the first turn runs", || {
            host.store().fold(&tid).unwrap().active_run_id.is_some()
        })
        .await;
        // A follow-up waits behind the running turn; then the folder goes.
        send_to(&host, &tid, "second").await;
        sh(
            &f.root,
            &["worktree", "remove", "--force", outside.to_str().unwrap()],
        );
        // An engine that could start a new session: it must not be started either.
        let starts = fake.start_cwds().len();
        assert!(fake.finish_turn(&tid, "done"));

        eventually_true("Retry or drop opens for the follow-up", || {
            open_hold(&host, &tid).is_some()
        })
        .await;
        let context = open_hold(&host, &tid).unwrap().context.unwrap_or_default();
        assert!(
            context.starts_with("GOAT could not restore the missing worktree:"),
            "{context}"
        );
        assert_eq!(runs_started(&host, &tid), 2);
        assert!(
            host.store().fold(&tid).unwrap().active_run_id.is_none(),
            "the follow-up never ran in the old session"
        );
        assert_eq!(
            fake.start_cwds().len(),
            starts,
            "no new engine session either"
        );
        host.shutdown().await;
    }

    /// The restore a start asks for refuses, before touching anything: a path outside the managed
    /// worktrees folder, a symlinked final component, a folder that holds other files, and a
    /// project with neither the branch nor any commit to start it from.
    #[tokio::test]
    async fn the_start_restore_refuses_unmanaged_symlinked_occupied_and_baseless_worktrees() {
        use crate::worktree::restore::restore_missing_for_start;
        use goat2_contracts::ThreadId;

        // Not managed.
        let f = fixture().await;
        let outside = f.root.parent().unwrap().join("elsewhere").join("wt");
        let tid = ThreadId::from("thr_refuse_unmanaged");
        let host = worktree_thread_host(&f, &outside, "r/x", &tid).await;
        let err = restore_missing_for_start(&host, &tid).await.unwrap_err();
        assert!(
            err.message
                .contains("only restores worktrees in its worktrees folder"),
            "{err:?}"
        );
        assert!(!outside.exists());
        host.shutdown().await;

        // A symlinked final component inside the managed folder.
        #[cfg(unix)]
        {
            let f = fixture().await;
            let parent = f.data.join("worktrees").join("project");
            std::fs::create_dir_all(&parent).unwrap();
            let target = f.root.parent().unwrap().join("link-target");
            let link = parent.join("linked");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            let tid = ThreadId::from("thr_refuse_symlink");
            let host = worktree_thread_host(&f, &link, "r/x", &tid).await;
            let err = restore_missing_for_start(&host, &tid).await.unwrap_err();
            assert!(err.message.contains("symbolic link"), "{err:?}");
            assert!(!target.exists(), "nothing was created through the link");
            host.shutdown().await;
        }

        // A folder with other files at the recorded path.
        let f = fixture().await;
        let occupied = f.data.join("worktrees").join("project").join("occupied");
        std::fs::create_dir_all(&occupied).unwrap();
        std::fs::write(occupied.join("notes.txt"), "mine\n").unwrap();
        let tid = ThreadId::from("thr_refuse_occupied");
        let host = worktree_thread_host(&f, &occupied, "r/x", &tid).await;
        let err = restore_missing_for_start(&host, &tid).await.unwrap_err();
        assert!(err.message.contains("A folder with other files"), "{err:?}");
        assert_eq!(
            std::fs::read_to_string(occupied.join("notes.txt")).unwrap(),
            "mine\n"
        );
        assert!(!occupied.join(".git").exists());
        host.shutdown().await;

        // Neither the branch nor a base: the project has no commit at all.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("empty");
        std::fs::create_dir_all(&root).unwrap();
        sh(&root, &["init", "-q", "-b", "main"]);
        let f = Fixture {
            data: dir.path().join("data"),
            root,
            git: Git::default(),
            _dir: dir,
        };
        let wt = f.data.join("worktrees").join("empty").join("gone");
        let tid = ThreadId::from("thr_refuse_baseless");
        let host = worktree_thread_host(&f, &wt, "r/gone", &tid).await;
        let err = restore_missing_for_start(&host, &tid).await.unwrap_err();
        assert!(
            err.message.contains("no commit to start it from"),
            "{err:?}"
        );
        assert!(!wt.join(".git").exists());
        host.shutdown().await;
    }

    /// P5-07 cleanup rules with only `worktree_on_merge` on (no age, keep count or delete rule).
    fn only_on_merge() -> goat2_contracts::WorktreeCleanupRules {
        use goat2_contracts::{StorageCleanupSettings, WorktreeCleanupRules, WorktreeKeepWhen};
        let mut rules = WorktreeCleanupRules::from(&StorageCleanupSettings::default());
        rules.worktree_after_days = None;
        rules.worktree_settled_after_days = None;
        rules.worktree_keep_recent = None;
        rules.worktree_on_delete = false;
        rules.worktree_on_archive = false;
        rules.worktree_unchanged = false;
        rules.worktree_on_merge = true;
        rules.worktree_snapshot_changes = false;
        rules.worktree_keep_when = WorktreeKeepWhen::UncommittedChanges;
        rules
    }

    /// A linked pull request of `repo` from `head`, merged a minute from now (after the thread and
    /// its HEAD commit), or open.
    fn linked_pr(
        number: u32,
        repo: &str,
        head: &str,
        merged: bool,
    ) -> goat2_contracts::PullRequestSummary {
        let merged_at = (chrono::Utc::now() + chrono::Duration::minutes(1)).to_rfc3339();
        let mut pr = serde_json::json!({
            "host": "github.com", "repository": repo, "number": number,
            "url": format!("https://github.com/{repo}/pull/{number}"),
            "state": if merged { "merged" } else { "open" },
            "title": "t", "headBranch": head, "baseBranch": "main", "isDraft": false,
            "updatedAt": null, "syncedAt": "2026-12-09T00:00:00Z"
        });
        if merged {
            pr["mergedAt"] = serde_json::json!(merged_at);
        }
        serde_json::from_value(pr).unwrap()
    }

    fn decision_for<'a>(
        decisions: &'a [crate::worktree::cleanup_run::Decision],
        wt: &Path,
    ) -> &'a crate::worktree::cleanup_run::Decision {
        decisions
            .iter()
            .find(|d| real_path(&d.facts.entry.path) == real_path(wt))
            .unwrap_or_else(|| panic!("{} not planned: {decisions:?}", wt.display()))
    }

    // P5-07 worktree_on_merge: a linked pull request found from this worktree, from its branch, that
    // merged reaches a clean, idle worktree. Another branch's, another checkout's (same branch name,
    // other repository) or one with an open pull request of the same branch beside it does not; a
    // dirty or live worktree stays, and so does one whose branch moved on after the merge.
    #[tokio::test]
    async fn worktree_on_merge_reaches_a_clean_idle_worktree_of_the_merged_branch() {
        use crate::worktree::cleanup_run::plan;

        let f = fixture().await;
        let wt = worktree(&f, "r/merged").await;
        let tid = goat2_contracts::ThreadId::from("thr_merged");
        let host = worktree_thread_host(&f, &wt, "r/merged", &tid).await;
        let rules = only_on_merge();
        let now = chrono::Utc::now().timestamp_millis();

        let before = plan(&host, &rules, now).await.unwrap();
        assert_eq!(decision_for(&before, &wt).remove, None, "{before:?}");

        // A merged pull request of another branch, or of the same branch name found from another
        // checkout, is not this worktree's.
        let forge = host.forge();
        forge.link_thread_pr(
            tid.clone(),
            wt.clone(),
            linked_pr(5, "acme/repo", "r/other", true),
        );
        forge.link_thread_pr(
            tid.clone(),
            f.root.clone(),
            linked_pr(6, "acme/other", "r/merged", true),
        );
        let other = plan(&host, &rules, now).await.unwrap();
        assert_eq!(decision_for(&other, &wt).remove, None, "{other:?}");

        forge.link_thread_pr(
            tid.clone(),
            wt.clone(),
            linked_pr(7, "acme/repo", "r/merged", true),
        );
        let merged = plan(&host, &rules, now).await.unwrap();
        assert_eq!(
            decision_for(&merged, &wt).remove.as_deref(),
            Some("pull request #7 was merged"),
            "{merged:?}"
        );

        // Dirty, without a snapshot to cover it: kept.
        std::fs::write(wt.join("wip.txt"), "unsaved\n").unwrap();
        let dirty = plan(&host, &rules, now).await.unwrap();
        let d = decision_for(&dirty, &wt);
        assert_eq!(d.remove, None);
        assert!(d.keep.starts_with("has uncommitted changes"), "{d:?}");
        std::fs::remove_file(wt.join("wip.txt")).unwrap();

        // An agent session still open in it: kept.
        host.runtime_table()
            .lock()
            .unwrap()
            .entry(tid.clone())
            .or_default()
            .session_alive = true;
        let live = plan(&host, &rules, now).await.unwrap();
        let d = decision_for(&live, &wt);
        assert_eq!(d.remove, None);
        assert_eq!(d.keep, "thread is running or has pending work");
        host.runtime_table()
            .lock()
            .unwrap()
            .entry(tid.clone())
            .or_default()
            .session_alive = false;

        // The branch moved on after the merge (a commit made after it): kept.
        let late = goat2_host_testkit::git()
            .args([
                "-c",
                "user.name=T",
                "-c",
                "user.email=t@goat.invalid",
                "commit",
                "-q",
            ])
            .args(["--allow-empty", "-m", "after the merge"])
            .env("GIT_COMMITTER_DATE", "2099-01-01T00:00:00Z")
            .current_dir(&wt)
            .output()
            .unwrap();
        assert!(late.status.success(), "{late:?}");
        let moved = plan(&host, &rules, now).await.unwrap();
        let d = decision_for(&moved, &wt);
        assert_eq!(d.remove, None);
        assert_eq!(d.keep, "has commits after pull request #7 merged");
        sh(&wt, &["reset", "-q", "--hard", "HEAD~1"]);
        assert!(
            decision_for(&plan(&host, &rules, now).await.unwrap(), &wt)
                .remove
                .is_some()
        );

        // An open pull request of the same repository and branch: not shipped yet.
        forge.link_thread_pr(
            tid.clone(),
            wt.clone(),
            linked_pr(8, "acme/repo", "r/merged", false),
        );
        let open = plan(&host, &rules, now).await.unwrap();
        assert_eq!(decision_for(&open, &wt).remove, None, "{open:?}");
        host.shutdown().await;
    }

    // P5-07 otherGoatHomes: a worktree another GOAT home beside this data dir records is never
    // planned, even when a rule reaches it here (here: no thread of this host uses it).
    #[tokio::test]
    async fn a_worktree_another_goat_home_records_is_kept() {
        use crate::worktree::cleanup_run::plan;
        use goat2_contracts::{StorageCleanupSettings, WorktreeCleanupRules};

        let f = fixture().await;
        let wt = worktree(&f, "r/other-home").await;
        let host = project_host(&f).await;
        let mut rules = WorktreeCleanupRules::from(&StorageCleanupSettings::default());
        rules.worktree_on_delete = true;
        let later = chrono::Utc::now().timestamp_millis() + 2 * 60 * 60 * 1000;
        let free = plan(&host, &rules, later).await.unwrap();
        assert!(decision_for(&free, &wt).remove.is_some(), "{free:?}");

        let dev = f.data.parent().unwrap().join(".goat2-dev");
        std::fs::create_dir_all(dev.join("worktrees")).unwrap();
        std::fs::write(
            dev.join("worktrees/managed.json"),
            serde_json::json!({"version": 1, "records": [{
                "worktreePath": wt, "mainCheckout": f.root, "threadId": "thr_dev", "createdAt": 1
            }]})
            .to_string(),
        )
        .unwrap();
        let held = plan(&host, &rules, later).await.unwrap();
        let d = decision_for(&held, &wt);
        assert_eq!(d.remove, None);
        assert_eq!(
            d.keep,
            "another GOAT app on this machine uses this worktree"
        );
        host.shutdown().await;
    }

    // #7237: a deleted thread can be restored for 7 days, and a removal's snapshot has no ignored files. Its
    // folder stays while it holds local files. Restored, expired or without local files, it goes as before.
    #[tokio::test]
    async fn the_folder_of_a_restorable_thread_keeps_its_local_files() {
        use crate::worktree::cleanup_run::plan;
        use goat2_contracts::{StorageCleanupSettings, WorktreeCleanupRules};

        let f = fixture().await;
        std::fs::write(f.root.join(".gitignore"), ".env\n").unwrap();
        sh(&f.root, &["add", ".gitignore"]);
        sh(&f.root, &["commit", "-q", "-m", "ignore"]);
        let env = worktree(&f, "r/env").await;
        std::fs::write(env.join(".env"), "A=1").unwrap();
        let clean = worktree(&f, "r/clean").await;
        let host = project_host(&f).await;
        let mut rules = WorktreeCleanupRules::from(&StorageCleanupSettings::default());
        rules.worktree_on_delete = true;
        let now = chrono::Utc::now();
        let later = now.timestamp_millis() + 2 * 60 * 60 * 1000;
        let receipts = f.data.join("thread-delete-receipts.json");
        let write = |restored_at: Option<&str>, days: i64| {
            let of = |id: &str, folder: &Path| {
                serde_json::json!({
                    "receiptId": id, "threadId": id, "worktreePath": folder,
                    "deletedAt": now.to_rfc3339(), "snapshotDir": "x", "restoredAt": restored_at,
                    "expiresAt": (now + chrono::Duration::days(days)).to_rfc3339(),
                })
            };
            let file =
                serde_json::json!({"version": 1, "receipts": [of("a", &env), of("b", &clean)]});
            std::fs::write(&receipts, file.to_string()).unwrap();
        };

        write(None, 7);
        let held = plan(&host, &rules, later).await.unwrap();
        let kept = decision_for(&held, &env);
        assert_eq!(kept.remove, None);
        assert_eq!(
            kept.keep,
            "its deleted thread can still be restored and it has local files git ignores"
        );
        assert!(decision_for(&held, &clean).remove.is_some(), "{held:?}");

        for (restored, days) in [(Some("2026-01-01T00:00:00Z"), 7), (None, -1)] {
            write(restored, days);
            let free = plan(&host, &rules, later).await.unwrap();
            assert!(decision_for(&free, &env).remove.is_some(), "{free:?}");
        }

        std::fs::write(&receipts, "not json").unwrap();
        let unknown = plan(&host, &rules, later).await.unwrap();
        assert_eq!(decision_for(&unknown, &env).remove, None);
        host.shutdown().await;
    }

    // P5-07 real bytes: a cleanup that removes a worktree reports what it held on disk and frees it.
    #[tokio::test]
    async fn a_removed_worktree_reports_its_measured_bytes() {
        use crate::worktree::cleanup_run::run;
        use goat2_contracts::storage_cleanup::{StorageCleanupOutcome, StorageCleanupTrigger};

        let f = fixture().await;
        let wt = old_worktree(&f, "sized");
        let host = project_host(&f).await;
        cleanup_rules(&host, false);
        let report = run(&host, StorageCleanupTrigger::Manual).await.unwrap();
        let entry = report
            .entries
            .iter()
            .find(|e| e.outcome == StorageCleanupOutcome::Removed)
            .unwrap_or_else(|| panic!("nothing removed: {report:?}"));
        let bytes = entry.bytes.expect("measured bytes");
        assert!(bytes > 0 && entry.files.is_some_and(|n| n > 0), "{entry:?}");
        assert_eq!(report.bytes_freed, bytes, "{report:?}");
        assert!(!wt.exists());
        host.shutdown().await;
    }

    // R3 P1-4 + P2-1: scheduled cleanup (`cleanup_run::run`) snapshots, removes, restores, and
    // expires a managed bare-repo worktree with ZERO registered projects under
    // `safe.bareRepository=explicit`.
    #[tokio::test]
    async fn scheduled_cleanup_snapshots_removes_restores_and_expires_managed_bare_repo_worktree() {
        use crate::api::WsHost;
        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use crate::worktree::cleanup_run::run;
        use crate::worktree::restore::restore_thread_workspace;
        use goat2_contracts::storage_cleanup::{StorageCleanupOutcome, StorageCleanupTrigger};
        use goat2_contracts::{ThreadEnvMode, ThreadId, ThreadWorkspace, WorktreePreparation};
        use goat2_host_core::store::ThreadStore;

        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap();

        // Build an upstream repo with non-main default branch `release`, then clone it as a
        // verified managed bare repo under `<data>/repos/github.com/sched-org/sched-repo.git`.
        let upstream_work = dir.path().join("upstream-work");
        std::fs::create_dir_all(&upstream_work).unwrap();
        sh(&upstream_work, &["init", "-q", "-b", "release"]);
        std::fs::write(upstream_work.join("README.md"), "release-base\n").unwrap();
        sh(&upstream_work, &["add", "."]);
        sh(&upstream_work, &["commit", "-q", "-m", "init release"]);

        let canonical_url =
            goat2_contracts::HttpsRepoUrl::parse("https://github.com/sched-org/sched-repo.git")
                .unwrap();
        let bare =
            goat2_host_worktree::managed_repo::managed_repo_path(&data, &canonical_url).unwrap();
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        sh(
            dir.path(),
            &[
                "clone",
                "--bare",
                &upstream_work.to_string_lossy(),
                &bare.to_string_lossy(),
            ],
        );
        sh(
            &bare,
            &[
                "config",
                "goat2.managedCanonicalUrl",
                canonical_url.as_str(),
            ],
        );
        sh(
            &bare,
            &[
                "config",
                "remote.origin.fetch",
                "+refs/heads/*:refs/remotes/origin/*",
            ],
        );
        sh(&bare, &["fetch", "-q", "origin"]);
        // R4 P1-1: set origin URL to the exact canonical HTTPS URL so the managed bare repo
        // passes unified strict identity verification without any test-only origin relaxation.
        sh(
            &bare,
            &["remote", "set-url", "origin", canonical_url.as_str()],
        );
        sh(
            &bare,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/release",
            ],
        );
        assert!(
            goat2_host_worktree::managed_repo::is_verified_managed_bare_repo(&data, &bare),
            "managed bare repo must pass strict verification"
        );

        let wt_dir = data.join("worktrees").join("sched-repo");
        std::fs::create_dir_all(&wt_dir).unwrap();
        let wt = wt_dir.join("feat-sched");
        sh(
            &bare,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "feat-sched",
                &wt.to_string_lossy(),
                "origin/release",
            ],
        );
        let wt = wt.canonicalize().unwrap();
        // Add an uncommitted local file so cleanup MUST snapshot and restore MUST recover it.
        std::fs::write(wt.join("wip.txt"), "unsaved-managed-work\n").unwrap();

        let tid = ThreadId::new("thr_managed_sched_cleanup");
        // Age the folder before it is recorded: on macOS an mtime older than the folder's birth time
        // moves the birth time back too, and a recorded folder with another birth time is not GOAT's.
        // The check below catches the wrong order there; on Linux it holds in either order.
        age_worktree(&wt);
        crate::worktree::managed_record::insert(&data, &wt, &bare, tid.as_str()).unwrap();
        let records = crate::worktree::managed_record::load(&data).unwrap();
        assert!(
            records
                .iter()
                .any(|r| crate::worktree::managed_record::owns(r, &wt)),
            "the aged worktree must still be the recorded one: {records:?}"
        );

        // Open a Host with ZERO registered projects, and create an archived thread owning `wt`.
        let (store, _) = LaneAStore::open(&data).unwrap();
        let store = Arc::new(store);
        let mut card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        card.engine.cwd = wt.to_string_lossy().into_owned();
        let created = goat2_contracts::ThreadCreated {
            capability_ceiling: None,
            kind: goat2_contracts::ThreadKind::User,
            title: "managed-sched".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: Some(ThreadWorkspace {
                mode: ThreadEnvMode::Worktree,
                root: bare.to_string_lossy().into_owned(),
                worktree_path: Some(wt.to_string_lossy().into_owned()),
                branch: Some("feat-sched".into()),
                base_ref: Some("origin/release".into()),
                managed: true,
                preparation: Some(WorktreePreparation::Ready),
                note: None,
                repository: None,
                same_repository: None,
            }),
            client_request_id: None,
            request_hash: None,
            engine: card.engine,
            follow_up_mode: goat2_contracts::FollowUpMode::Steer,
            bot_work_kind: None,
            google_workspace_connectors: None,
        };
        store.create(&tid, created).unwrap();
        let opts = HostOptions::new(
            data.clone(),
            1,
            "token".into(),
            dir.path().display().to_string(),
        )
        .with_worktree_runtime(Arc::new(crate::WorktreeRuntimeDispatch));
        let host = Host::open(
            opts,
            store,
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        host.command(
            serde_json::from_value(serde_json::json!({
                "type": "archive_thread",
                "reqId": "arch-managed-1",
                "clientRequestId": "arch-managed-1",
                "threadId": tid.as_str(),
                "archived": true
            }))
            .unwrap(),
        )
        .await
        .expect("archive_thread succeeds");

        let _ = host.settings_store().update(|s| {
            use goat2_contracts::storage_cleanup::{
                WorktreeCleanup, WorktreeCleanupRules, WorktreeKeepWhen,
            };
            let mut rules = WorktreeCleanupRules::from(&s.storage_cleanup);
            rules.worktree_on_archive = true;
            rules.worktree_snapshot_changes = true;
            rules.worktree_keep_when = WorktreeKeepWhen::UncommittedChanges;
            s.worktree_cleanup = Some(WorktreeCleanup::Custom { rules });
            s.storage_cleanup.worktree_cleanup_preview = false;
            s.storage_cleanup.worktree_snapshot_days = Some(30);
        });

        // 1. Scheduled cleanup publishes snapshot ref on the bare repo and removes `wt`.
        let report = run(&host, StorageCleanupTrigger::Manual).await.unwrap();
        let entry = entry_for(&report, &wt);
        assert_eq!(
            entry.outcome,
            StorageCleanupOutcome::Removed,
            "scheduled cleanup must remove managed bare-repo worktree: {report:?}"
        );
        assert!(!wt.exists(), "worktree folder must be removed");
        let snap = host
            .forge_state()
            .worktree_snapshots()
            .latest_for_thread(&Git::default(), tid.as_str())
            .await
            .expect("published snapshot ref must resolve on managed bare repo");

        // 2. Host restore recovers `wt` and its dirty file from the published snapshot.
        restore_thread_workspace(&host, &tid, goat2_contracts::WorkspaceRestoreMode::Restore)
            .await
            .expect("restore_thread_workspace must succeed on managed bare repo");
        assert!(wt.exists(), "restored worktree must exist");
        assert_eq!(
            std::fs::read_to_string(wt.join("wip.txt")).unwrap(),
            "unsaved-managed-work\n"
        );

        // 3. Backdate the snapshot ledger row by 2 days and run scheduled cleanup with
        //    `worktree_snapshot_days = Some(1)` so `cleanup_run::run` expires the snapshot ref
        //    on the managed bare repo under `safe.bareRepository=explicit`.
        let ledger_path = data.join("worktree-snapshots.json");
        let mut ledger: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&ledger_path).unwrap()).unwrap();
        let old_ts = snap.created_at - 2 * 24 * 3_600_000;
        for row in ledger["snapshots"].as_array_mut().unwrap() {
            row["createdAt"] = serde_json::json!(old_ts);
        }
        std::fs::write(&ledger_path, serde_json::to_vec_pretty(&ledger).unwrap()).unwrap();
        let _ = host.settings_store().update(|s| {
            s.worktree_cleanup = Some(goat2_contracts::storage_cleanup::WorktreeCleanup::Off);
            s.storage_cleanup.worktree_snapshot_days = Some(1);
        });
        let _ = run(&host, StorageCleanupTrigger::Manual).await.unwrap();
        assert!(
            host.forge_state()
                .worktree_snapshots()
                .latest_for_thread(&Git::default(), tid.as_str())
                .await
                .is_none(),
            "scheduled cleanup must expire snapshot ref {} on managed bare repo",
            snap.snapshot_ref
        );
        host.shutdown().await;
    }

    /// Pauses the next cleanup pass of `host` after its plan, before any move; returns the run and
    /// the gate's (reached, release) pair.
    fn pause_after_plan(
        f: &Fixture,
        host: &crate::core::Host,
    ) -> (
        tokio::task::JoinHandle<Result<goat2_contracts::StorageCleanupReport, String>>,
        Arc<tokio::sync::Notify>,
        Arc<tokio::sync::Notify>,
    ) {
        use crate::worktree::cleanup_run::{AFTER_GATE, run};
        use goat2_contracts::storage_cleanup::StorageCleanupTrigger;
        let reached = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        AFTER_GATE
            .lock()
            .unwrap()
            .insert(f.data.clone(), (reached.clone(), release.clone()));
        let host = host.clone();
        let task = tokio::spawn(async move { run(&host, StorageCleanupTrigger::Manual).await });
        (task, reached, release)
    }

    fn entry_for<'a>(
        report: &'a goat2_contracts::StorageCleanupReport,
        wt: &Path,
    ) -> &'a goat2_contracts::storage_cleanup::StorageCleanupReportEntry {
        report
            .entries
            .iter()
            .find(|e| {
                e.path
                    .as_ref()
                    .is_some_and(|p| Path::new(&p.0).file_name() == wt.file_name())
            })
            .unwrap_or_else(|| panic!("{} not in the report: {report:?}", wt.display()))
    }

    // P5-07 gap (v1 storageCleanup.ts hasTerminal :537-547, :637, :760 @ 905c3e48af9): a live
    // terminal in a worktree keeps it, in the plan and when one opens between the plan and the move.
    #[tokio::test]
    async fn an_open_terminal_keeps_its_worktree_in_the_plan_and_before_the_move() {
        use crate::terminal::TerminalConfig;
        use crate::terminal::fake_core::FakeCore;
        use crate::worktree::cleanup_run::{plan, rules, run};
        use goat2_contracts::storage_cleanup::{StorageCleanupOutcome, StorageCleanupTrigger};

        let f = fixture().await;
        let wt = old_worktree(&f, "term-open");
        let core = FakeCore::start(vec![]).await;
        let data = f.data.clone();
        let socket = core.socket.clone();
        let host = project_host_with(&f, move |opts| {
            opts.terminal_config = Some(TerminalConfig {
                data_dir: data,
                socket,
                hc_program: None,
                history_lines: 5_000,
                history_bytes: 1 << 20,
            });
        })
        .await;
        cleanup_rules(&host, false);
        let terminals = host.files_state().terminals().clone();
        let now = chrono::Utc::now().timestamp_millis();
        let rules = rules(&host.settings_store().get()).unwrap();
        assert!(
            decision_for(&plan(&host, &rules, now).await.unwrap(), &wt)
                .remove
                .is_some()
        );

        let open = terminals
            .open("thr_shell", &wt.display().to_string(), vec![], 80, 24)
            .await
            .unwrap();
        let planned = plan(&host, &rules, now).await.unwrap();
        let d = decision_for(&planned, &wt);
        assert_eq!(d.remove, None, "{d:?}");
        assert_eq!(d.keep, "open terminal");
        terminals.close(&open.address).await.unwrap();

        // Opened after the plan reached it, before the move: the recheck keeps it.
        let (task, reached, release) = pause_after_plan(&f, &host);
        tokio::time::timeout(std::time::Duration::from_secs(60), reached.notified())
            .await
            .expect("the pass planned");
        let late = terminals
            .open(
                "thr_shell",
                &wt.join("sub").display().to_string(),
                vec![],
                80,
                24,
            )
            .await
            .unwrap();
        release.notify_one();
        let report = task.await.unwrap().unwrap();
        let e = entry_for(&report, &wt);
        assert_eq!(e.outcome, StorageCleanupOutcome::Kept, "{report:?}");
        assert_eq!(e.reason.0.as_str(), "open terminal", "{report:?}");
        assert!(wt.exists());

        terminals.close(&late.address).await.unwrap();
        // Opening the terminal touched the folder: age it again so the hour rule does not keep it.
        age_worktree(&wt);
        let report = run(&host, StorageCleanupTrigger::Manual).await.unwrap();
        assert_eq!(
            entry_for(&report, &wt).outcome,
            StorageCleanupOutcome::Removed,
            "{report:?}"
        );
        assert!(!wt.exists());
        host.shutdown().await;
    }

    // P5-07 gap (round-2 review P2 of #4707): an open pull request of the same branch linked between
    // the plan and the move stops a worktree_on_merge removal; the recheck matches the merge again.
    #[tokio::test]
    async fn an_open_pull_request_linked_after_the_plan_keeps_a_merged_worktree() {
        use goat2_contracts::storage_cleanup::{StorageCleanupOutcome, WorktreeCleanup};

        let f = fixture().await;
        let wt = worktree(&f, "r/merged-late").await;
        let tid = goat2_contracts::ThreadId::from("thr_merged_late");
        let host = worktree_thread_host(&f, &wt, "r/merged-late", &tid).await;
        let _ = host.settings_store().update(|s| {
            s.worktree_cleanup = Some(WorktreeCleanup::Custom {
                rules: only_on_merge(),
            });
            s.storage_cleanup.worktree_cleanup_preview = false;
        });
        let forge = host.forge();
        forge.link_thread_pr(
            tid.clone(),
            wt.clone(),
            linked_pr(7, "acme/repo", "r/merged-late", true),
        );

        let (task, reached, release) = pause_after_plan(&f, &host);
        tokio::time::timeout(std::time::Duration::from_secs(60), reached.notified())
            .await
            .expect("the pass planned");
        forge.link_thread_pr(
            tid.clone(),
            wt.clone(),
            linked_pr(8, "acme/repo", "r/merged-late", false),
        );
        release.notify_one();
        let report = task.await.unwrap().unwrap();
        let e = entry_for(&report, &wt);
        assert_eq!(e.outcome, StorageCleanupOutcome::Kept, "{report:?}");
        assert_eq!(
            e.reason.0.as_str(),
            "pull request changed since check",
            "{report:?}"
        );
        assert!(wt.exists());
        host.shutdown().await;
    }
}

mod worktree_safety_tests {
    use super::*;
    use crate::worktree::directory::{scratch_dir, scratch_root};
    use crate::worktree::prepare::{PrepareExtras, PrepareRequest, prepare, prepare_with_approval};
    use crate::worktree::remove_host::{RemoveRequest, host_remove_worktree};
    use crate::worktree::setup_script::{
        APPROVED_SETUP_SCRIPTS_FILE, ApprovedScriptDigests, SetupScriptApproval,
        approve_project_setup_script,
    };

    async fn strict_prepare(
        git: &Git,
        req: &PrepareRequest,
    ) -> Result<crate::worktree::prepare::Prepared, crate::worktree::prepare::PreparationFailure>
    {
        prepare_with_approval(git, req, &SetupScriptApproval::StrictFromDataDir, &|_| {
            Ok(())
        })
        .await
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

        // R1-L1b: the default refuses an unapproved script even before an approval store exists
        // (the card offers Approve & Run); `GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST=0` opts out.
        assert!(!data_dir.join(APPROVED_SETUP_SCRIPTS_FILE).exists());
        let default_refusal = prepare(&Git::default(), &mk_req("gate-default-missing"))
            .await
            .unwrap_err();
        assert_eq!(
            default_refusal.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(default_refusal.setup_script_approval.is_some());
        assert!(!sentinel.exists());
        // Strict mode (B1 card) still refuses an unapproved script with redacted details.
        let default_err = strict_prepare(&Git::default(), &mk_req("gate-default-strict"))
            .await
            .unwrap_err();
        assert_eq!(
            default_err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(default_err.can_retry);
        let details = default_err.setup_script_approval.as_ref().unwrap();
        assert_eq!(details.name, "Setup");
        assert_eq!(details.command, "***");
        assert_eq!(details.digest.len(), 64);
        assert!(default_err.error.contains("Setup"), "{}", default_err.error);
        assert!(
            default_err.error.contains("sha256:"),
            "{}",
            default_err.error
        );
        assert!(!sentinel.exists());

        let mut retry = mk_req("gate-default-strict");
        retry.resume = default_err.created.as_deref().cloned();
        assert!(
            retry.resume.is_some(),
            "failure must retain the new checkout"
        );
        retry.extras.skip_setup = true;
        strict_prepare(&Git::default(), &retry)
            .await
            .expect("skip permits this retry");
        assert!(!sentinel.exists(), "skipped setup must not execute");
        retry.extras.skip_setup = false;
        let refused_again = strict_prepare(&Git::default(), &retry).await.unwrap_err();
        assert_eq!(
            refused_again.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(!sentinel.exists());
        let checkout = PathBuf::from(&retry.resume.as_ref().unwrap().path);
        sh(&checkout, &["checkout", "-qb", "replacement-branch"]);
        retry.extras.skip_setup = true;
        let replaced = strict_prepare(&Git::default(), &retry).await.unwrap_err();
        assert!(
            replaced.error.contains("recorded branch"),
            "{}",
            replaced.error
        );
        assert!(!sentinel.exists());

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
        assert!(strict_err.can_retry);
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
        assert!(explicit_err.can_retry);
        assert!(!sentinel.exists());

        // R1-L1b: with an initialized store the default gate refuses too (it is on by default).
        ApprovedScriptDigests::new()
            .save_to_data_dir(&data_dir)
            .unwrap();
        let initialized_default = prepare(&Git::default(), &mk_req("gate-initialized"))
            .await
            .unwrap_err();
        assert!(initialized_default.setup_script_approval.is_some());
        assert!(!sentinel.exists());
        // Strict mode (B1 card) still refuses an unapproved script with redacted details.
        let init_err = strict_prepare(&Git::default(), &mk_req("gate-initialized-strict"))
            .await
            .unwrap_err();
        assert_eq!(
            init_err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(init_err.can_retry);
        assert!(init_err.error.contains("Setup"), "{}", init_err.error);
        assert!(init_err.error.contains("sha256:"), "{}", init_err.error);
        assert!(
            !sentinel.exists(),
            "unapproved setup script must never execute"
        );
        let secret = "sk-abcdefghijklmnop";
        let pg_secret = "synthetic-db-value-4821";
        let secret_command = format!("echo {secret}\nPGPASSWORD={pg_secret} psql\necho after");
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({"scripts":[{
                "name":"Setup", "command":secret_command, "runOnWorktreeCreate":true, "async":false
            }]})
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "secret in setup"]);
        let secret_err = strict_prepare(&Git::default(), &mk_req("gate-secret"))
            .await
            .unwrap_err();
        let body = goat2_contracts::TurnItemBody::WorkspacePreparation {
            error: secret_err.error,
            can_retry: secret_err.can_retry,
            log: secret_err.log,
            reason: Some(secret_err.reason),
            setup_script_approval: secret_err.setup_script_approval.map(|details| *details),
        };
        let serialized = serde_json::to_string(&body).unwrap();
        assert!(!serialized.contains(secret));
        assert!(!serialized.contains(pg_secret));
        assert!(serialized.contains("***"));

        // These strings stand in for credentials in forms that log redaction cannot
        // reliably recognize as shell syntax. Never include them in assertion output.
        use crate::store::ThreadStore;
        let (store, _) = crate::store::LaneAStore::open(&data_dir).unwrap();
        let thread_id = goat2_contracts::ThreadId::new("preview-test");
        let fixture: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        store
            .create(
                &thread_id,
                goat2_contracts::ThreadCreated {
                    capability_ceiling: None,
                    kind: goat2_contracts::ThreadKind::User,
                    title: "preview test".into(),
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
                    engine: fixture.engine,
                    follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        // The script's name is shown when it reads as a plain label (so a person sees which
        // script asks for approval); a name that may carry a credential is hidden whole. The
        // command stays opaque either way.
        let command = "node scripts/setup-worktree.ts";
        let names = [
            ("Setup Worktree", "Setup Worktree", None),
            (
                "Setup password=synthetic-name-5829",
                "***",
                Some("synthetic-name-5829"),
            ),
            (
                "REDIS_AUTH=synthetic-redis-name-5829",
                "***",
                Some("synthetic-redis-name-5829"),
            ),
            (
                "Setup glpat-abcdefghijklmnopqrst",
                "***",
                Some("glpat-abcdefghijklmnopqrst"),
            ),
            (
                "CREDENTIALS=synthetic-credential-5829",
                "***",
                Some("synthetic-credential-5829"),
            ),
            (
                "SESSION=synthetic-session-5829",
                "***",
                Some("synthetic-session-5829"),
            ),
        ];
        for (index, (name, expected, canary)) in names.iter().enumerate() {
            std::fs::write(
                root.join("goat.json"),
                serde_json::json!({"scripts":[{
                    "name": name, "command": command, "runOnWorktreeCreate": true, "async": false
                }]})
                .to_string(),
            )
            .unwrap();
            sh(&root, &["add", "goat.json"]);
            sh(&root, &["commit", "-qm", "setup name test"]);
            let failure = strict_prepare(&Git::default(), &mk_req(&format!("gate-name-{index}")))
                .await
                .unwrap_err();
            let details = failure.setup_script_approval.as_ref().unwrap();
            assert_eq!(&details.name, expected);
            assert_eq!(details.command, "***");
            let events = crate::worktree::wiring::prepared_events(&thread_id, None, Err(failure));
            let emitted = store.append(&thread_id, events).unwrap();
            let payload = serde_json::to_string(&emitted.lines).unwrap();
            if let Some(canary) = canary {
                assert!(!payload.contains(canary), "name case {index} leaked");
            } else {
                assert!(payload.contains(name));
            }
            assert!(!payload.contains(command));
        }
        let cases = [
            (
                "REDISCLI_AUTH=synthetic-redis-5829 redis-cli ping",
                "synthetic-redis-5829",
            ),
            (
                "MYSQL_PWD=synthetic-mysql-5829 mysql",
                "synthetic-mysql-5829",
            ),
            ("redis-cli -a synthetic-cli-5829 ping", "synthetic-cli-5829"),
            (
                "PGPASS\\\nWORD=synthetic-split-5829 psql",
                "synthetic-split-5829",
            ),
        ];
        for (index, (command, canary)) in cases.iter().enumerate() {
            std::fs::write(
                root.join("goat.json"),
                serde_json::json!({"scripts":[{
                    "name":"Setup", "command":command, "runOnWorktreeCreate":true, "async":false
                }]})
                .to_string(),
            )
            .unwrap();
            sh(&root, &["add", "goat.json"]);
            sh(&root, &["commit", "-qm", "setup test"]);
            let failure =
                strict_prepare(&Git::default(), &mk_req(&format!("gate-redaction-{index}")))
                    .await
                    .unwrap_err();
            assert!(failure.setup_script_approval.as_ref().unwrap().command == "***");
            let events = crate::worktree::wiring::prepared_events(&thread_id, None, Err(failure));
            let emitted = store.append(&thread_id, events).unwrap();
            let stored = store.read_after(&thread_id, 0).unwrap();
            for payload in [
                serde_json::to_string(&emitted.lines).unwrap(),
                serde_json::to_string(&stored).unwrap(),
            ] {
                assert!(!payload.contains(canary));
                assert!(!payload.contains(command));
                assert!(payload.contains("***"));
            }
        }

        // A path extracted from the command is not necessarily recognizable as a secret.
        let canary = "synthetic-path-value-5829";
        let command = format!("sh ../{canary}/setup.sh");
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({"scripts":[{
                "name":"Setup", "command":command, "runOnWorktreeCreate":true, "async":false
            }]})
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "setup path test"]);
        let failure = strict_prepare(&Git::default(), &mk_req("gate-redaction-path"))
            .await
            .unwrap_err();
        assert_eq!(
            failure.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(!failure.can_retry);
        assert!(failure.setup_script_approval.is_none());
        assert!(
            failure
                .error
                .contains("check the setup script, its referenced files")
        );
        assert!(!failure.error.contains(canary));
        let preparation_log = failure.log.as_deref().unwrap();
        assert!(preparation_log.contains("check the setup script, its referenced files"));
        assert!(!preparation_log.contains(canary));
        let events = crate::worktree::wiring::prepared_events(&thread_id, None, Err(failure));
        let emitted = store.append(&thread_id, events).unwrap();
        let stored = store.read_after(&thread_id, 0).unwrap();
        for payload in [
            serde_json::to_string(&emitted.lines).unwrap(),
            serde_json::to_string(&stored).unwrap(),
        ] {
            assert!(!payload.contains(canary));
            assert!(!payload.contains(&command));
            assert!(payload.contains("check the setup script, its referenced files"));
        }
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
        )
        .with_worktree_runtime(std::sync::Arc::new(crate::WorktreeRuntimeDispatch));
        opts.skills_home_dir = Some(home.clone());
        let host = crate::core::Host::open(
            opts,
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(&data_dir).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        host.forge_state()
            .projects()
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
    fn verify_restore_setup_script_handles_distinct_project_root_and_worktree_path_fail_closed() {
        let strict_child = std::env::var_os("GOAT2_TEST_RESTORE_STRICT_CHILD").is_some();
        if !strict_child {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .arg("verify_restore_setup_script_handles_distinct_project_root_and_worktree_path_fail_closed")
                .env("GOAT2_TEST_RESTORE_STRICT_CHILD", "1")
                .env("GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST", "1")
                .status().unwrap();
            assert!(status.success());
        }
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let project_root = dir.path().join("project-root");
        let worktree_path = dir.path().join("worktrees/project-root/feat-restore");
        std::fs::create_dir_all(project_root.join("scripts")).unwrap();
        std::fs::create_dir_all(worktree_path.join("scripts")).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();

        // Put DIFFERENT script contents in project_root vs worktree_path so swapping the two
        // arguments fails both the project_root lookup and the referenced-file hash!
        std::fs::write(
            project_root.join("scripts/setup.sh"),
            "#!/bin/sh\necho root\n",
        )
        .unwrap();
        std::fs::write(
            worktree_path.join("scripts/setup.sh"),
            "#!/bin/sh\necho worktree\n",
        )
        .unwrap();

        let spec = ProjectScriptSpec {
            id: "setup".into(),
            name: "Setup".into(),
            command: "./scripts/setup.sh".into(),
            run_on_worktree_create: true,
            run_async: Some(false),
        };

        let missing = crate::worktree::restore::verify_restore_setup_script(
            &data_dir,
            &project_root,
            &worktree_path,
            &spec,
        );
        if strict_child {
            assert!(missing.unwrap_err().contains("not approved"));
        } else {
            missing.unwrap();
        }

        // Approve scoped to `project_root` with referenced file bytes from `worktree_path`.
        approve_project_setup_script(&data_dir, &project_root, &worktree_path, &spec).unwrap();

        // With the parameter-swap fix, (project_root, worktree_path) verifies cleanly.
        crate::worktree::restore::verify_restore_setup_script(
            &data_dir,
            &project_root,
            &worktree_path,
            &spec,
        )
        .expect("approved setup script must verify when project_root != worktree_path");

        // Tampering with the referenced script inside `worktree_path` must fail closed.
        std::fs::write(
            worktree_path.join("scripts/setup.sh"),
            "#!/bin/sh\necho tampered\n",
        )
        .unwrap();
        let mismatch = crate::worktree::restore::verify_restore_setup_script(
            &data_dir,
            &project_root,
            &worktree_path,
            &spec,
        );
        if strict_child {
            assert!(mismatch.unwrap_err().contains("SHA-256 mismatch"));
        } else {
            mismatch.unwrap();
        }
    }

    #[tokio::test]
    async fn goat_json_project_synced_via_project_service_prepares_rejects_tamper_and_reapproves() {
        use crate::projects::{ProjectPatch, Projects, ProjectsOptions};
        use goat2_contracts::{ProjectId, ProjectScript};

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let root = repo(dir.path(), "project");

        let marker1 = dir.path().join("goat-json-v1-ran");
        let cmd1 = format!("echo v1 > '{}'", marker1.display());
        std::fs::write(
            root.join("goat.json"),
            format!(
                r#"{{
  // Lenient JSONC comment should be handled identically by approval and prepare.
  "scripts": [{{
    "name": "Setup",
    "command": {cmd},
    "runOnWorktreeCreate": true,
    "async": false,
  }}],
}}"#,
                cmd = serde_json::to_string(&cmd1).unwrap()
            ),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "add goat.json setup script"]);

        // 1. Person opens the repo folder via ProjectService::open_folder (no explicit project.scripts):
        //    unified approval seeding must approve the repo's goat.json setup script.
        let projects = Projects::open(ProjectsOptions::for_data_dir(&data_dir)).unwrap();
        let (project, created) = projects
            .open_folder(
                &root.display().to_string(),
                ProjectId::new("proj-goat-json"),
                None,
            )
            .unwrap();
        assert!(created);
        assert!(project.scripts.is_empty());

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

        strict_prepare(&Git::default(), &mk_req("goat-json-open-ok"))
            .await
            .expect("goat.json setup script approved via ProjectService::open_folder must prepare cleanly");
        assert!(marker1.exists(), "goat.json v1 setup script must run");

        // 2. Modifying goat.json after approval (tampering / unapproved change) must fail closed.
        let marker2 = dir.path().join("goat-json-v2-ran");
        let cmd2 = format!("echo v2 > '{}'", marker2.display());
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": cmd2,
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "modify goat.json setup script"]);

        let tampered_err = strict_prepare(&Git::default(), &mk_req("goat-json-tampered"))
            .await
            .unwrap_err();
        assert_eq!(
            tampered_err.reason,
            goat2_contracts::PreparationFailureReason::SetupScript
        );
        assert!(tampered_err.can_retry);
        assert!(
            tampered_err.error.contains("SHA-256 mismatch"),
            "modified goat.json must fail closed: {}",
            tampered_err.error
        );
        assert!(
            !marker2.exists(),
            "tampered goat.json setup script must never execute"
        );

        // 2b. Re-opening an already-live project via open_folder must NOT silently overwrite
        //     the existing approval with the tampered goat.json digest.
        let (_, reopened_created) = projects
            .open_folder(
                &root.display().to_string(),
                ProjectId::new("proj-goat-json-reopen"),
                None,
            )
            .unwrap();
        assert!(!reopened_created);
        let still_tampered = strict_prepare(&Git::default(), &mk_req("goat-json-still-tampered"))
            .await
            .unwrap_err();
        assert!(
            still_tampered.error.contains("SHA-256 mismatch"),
            "re-opening live folder must not auto-approve modified goat.json: {}",
            still_tampered.error
        );
        assert!(!marker2.exists());

        // 3. Re-approving the updated goat.json via ProjectService::approve_setup_script(..., None)
        //    unblocks worktree creation cleanly.
        let reapproved_digest = projects
            .approve_setup_script(&project.id, None, None)
            .expect("approve_setup_script(None) must resolve and approve goat.json");
        assert_eq!(reapproved_digest.len(), 64);

        strict_prepare(&Git::default(), &mk_req("goat-json-reapproved-ok"))
            .await
            .expect("re-approved goat.json setup script must prepare cleanly");
        assert!(
            marker2.exists(),
            "re-approved goat.json v2 setup script must run"
        );

        // 4. Updating project.scripts to override goat.json and approving via
        //    approve_setup_script(..., None) must be honored by prepare.rs (matching restore.rs).
        let marker3 = dir.path().join("project-scripts-v3-ran");
        let cmd3 = format!("echo v3 > '{}'", marker3.display());
        let project_script: ProjectScript = serde_json::from_value(serde_json::json!({
            "id": "proj-setup",
            "name": "ProjectSetup",
            "command": cmd3,
            "icon": "play",
            "runOnWorktreeCreate": true,
            "async": false
        }))
        .unwrap();
        let mut patch = ProjectPatch::new(project.id.clone());
        patch.scripts = Some(vec![project_script]);
        let updated = projects.update(patch).unwrap();

        // Before approving the new project.scripts script, prepare must fail closed (unapproved).
        let unapproved_override =
            strict_prepare(&Git::default(), &mk_req("project-scripts-unapproved"))
                .await
                .unwrap_err();
        assert!(
            unapproved_override.error.contains("not approved"),
            "unapproved project.scripts override must fail closed: {}",
            unapproved_override.error
        );
        assert!(!marker3.exists());

        // Re-approving via approve_setup_script(..., None) resolves project.scripts and unblocks prepare.
        std::fs::remove_file(&marker2).unwrap();
        let proj_digest = projects
            .approve_setup_script(&updated.id, None, None)
            .expect("approve_setup_script(None) must resolve and approve project.scripts");
        assert_eq!(proj_digest.len(), 64);

        strict_prepare(&Git::default(), &mk_req("project-scripts-override-ok"))
            .await
            .expect("project.scripts setup script must override goat.json in prepare");
        assert!(
            marker3.exists(),
            "project.scripts setup script must execute during prepare"
        );
        assert!(
            !marker2.exists(),
            "goat.json fallback must not run when project.scripts defines a setup script"
        );
        // Verify restore.rs's unified resolver agrees on the exact same script.
        assert_eq!(
            crate::worktree::setup_script::resolve_setup_script(&updated.scripts, &root)
                .map(|s| (s.name, s.command)),
            Some(("ProjectSetup".to_owned(), cmd3))
        );
    }

    #[tokio::test]
    async fn startup_seed_existing_projects_approves_goat_json_and_project_scripts_unified() {
        use crate::projects::{ProjectCreate, Projects, ProjectsOptions};
        use crate::worktree::setup_script::seed_existing_project_approvals_once;
        use goat2_contracts::{ProjectId, ProjectScript, ProjectText};

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();

        let root_a = repo(dir.path(), "repo-goat-json");
        let marker_a = dir.path().join("seed-goat-json-ran");
        std::fs::write(
            root_a.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "SetupA",
                    "command": format!("echo a > '{}'", marker_a.display()),
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root_a, &["add", "goat.json"]);
        sh(&root_a, &["commit", "-qm", "add goat.json"]);

        let root_b = repo(dir.path(), "repo-project-scripts");
        let marker_b = dir.path().join("seed-project-scripts-ran");
        let script_b: ProjectScript = serde_json::from_value(serde_json::json!({
            "id": "setup-b",
            "name": "SetupB",
            "command": format!("echo b > '{}'", marker_b.display()),
            "icon": "play",
            "runOnWorktreeCreate": true,
            "async": false
        }))
        .unwrap();

        let projects = Projects::open(ProjectsOptions::for_data_dir(&data_dir)).unwrap();
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new("proj-a"),
                title: ProjectText::parse("Repo A").unwrap(),
                workspace_root: root_a.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new("proj-b"),
                title: ProjectText::parse("Repo B").unwrap(),
                workspace_root: root_b.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: Some(vec![script_b]),
                key: None,
            })
            .unwrap();

        let live = projects.list(false);
        let seeded = seed_existing_project_approvals_once(&data_dir, &live).unwrap();
        assert_eq!(
            seeded, 2,
            "one-time migration must seed both goat.json and project.scripts projects"
        );

        let mk_req = |root: &Path, branch: &str| PrepareRequest {
            project_title: "project".into(),
            project_root: root.to_path_buf(),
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

        strict_prepare(&Git::default(), &mk_req(&root_a, "seed-a-ok"))
            .await
            .expect("seeded goat.json project must prepare cleanly");
        assert!(marker_a.exists());

        strict_prepare(&Git::default(), &mk_req(&root_b, "seed-b-ok"))
            .await
            .expect("seeded project.scripts project must prepare cleanly");
        assert!(marker_b.exists());
    }

    #[tokio::test]
    async fn person_ws_create_project_seeds_goat_json_once_and_replay_preserves_approval() {
        use crate::api::WsHost;
        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use goat2_contracts::ClientFrame;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let root = repo(dir.path(), "ws-goat-json");

        let marker = dir.path().join("ws-goat-json-ran");
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": format!("echo ok > '{}'", marker.display()),
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "add goat.json setup"]);

        let (store, _) = LaneAStore::open(&data_dir).unwrap();
        let fake = Arc::new(FakeEngine::new(FakeScript::default()));
        let opts = HostOptions::new(
            data_dir.clone(),
            1,
            "ui-token".into(),
            root.display().to_string(),
        )
        .with_worktree_runtime(std::sync::Arc::new(crate::WorktreeRuntimeDispatch));
        let host = Host::open(
            opts,
            Arc::new(store),
            fake,
            StallRecorder::open(&data_dir).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();

        let ws_create: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "create_project",
            "reqId": "r-ws-create-1",
            "clientRequestId": "ws-create-goat-json-1",
            "title": "WS Goat Json",
            "workspaceRoot": root.display().to_string()
        }))
        .unwrap();
        host.command(ws_create.clone()).await.unwrap();

        let mk_req = |branch: &str| PrepareRequest {
            project_title: "WS Goat Json".into(),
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

        // Replaying the exact same WS create_project request must NOT revoke the seeded approval.
        host.command(ws_create.clone()).await.unwrap();
        strict_prepare(&Git::default(), &mk_req("ws-create-ok"))
            .await
            .expect("person WS create_project without explicit scripts must seed goat.json");
        assert!(marker.exists());

        // Tampering goat.json and replaying the same create_project request must STAY fail-closed.
        let tamper_marker = dir.path().join("ws-tamper-ran");
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": format!("echo pwn > '{}'", tamper_marker.display()),
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "tamper goat.json"]);

        host.command(ws_create).await.unwrap();
        let refused = strict_prepare(&Git::default(), &mk_req("ws-create-tampered"))
            .await
            .unwrap_err();
        assert!(
            refused.error.contains("SHA-256 mismatch"),
            "create_project replay must never approve tampered goat.json: {}",
            refused.error
        );
        assert!(!tamper_marker.exists());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn goat_json_saves_never_flip_approval_and_replay_does_not_reseed_after_revoke() {
        use crate::api::WsHost;
        use crate::core::{Host, HostOptions};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use goat2_contracts::ClientFrame;
        use std::sync::Arc;

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();
        let root = repo(dir.path(), "no-flip-goat-json");

        let marker = dir.path().join("no-flip-ran");
        std::fs::write(
            root.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": format!("echo ok > '{}'", marker.display()),
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root, &["add", "goat.json"]);
        sh(&root, &["commit", "-qm", "add goat.json"]);

        let (store, _) = LaneAStore::open(&data_dir).unwrap();
        let fake = Arc::new(FakeEngine::new(FakeScript::default()));
        let opts = HostOptions::new(
            data_dir.clone(),
            1,
            "ui-token".into(),
            root.display().to_string(),
        )
        .with_worktree_runtime(std::sync::Arc::new(crate::WorktreeRuntimeDispatch));
        let host = Host::open(
            opts,
            Arc::new(store),
            fake,
            StallRecorder::open(&data_dir).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();

        let ws_create: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "create_project",
            "reqId": "r-nf-create",
            "clientRequestId": "nf-create-1",
            "title": "No Flip",
            "workspaceRoot": root.display().to_string()
        }))
        .unwrap();
        let created = host.command(ws_create.clone()).await.unwrap();
        let project_id = created
            .project_created
            .expect("project_created")
            .project
            .id
            .as_str()
            .to_owned();

        let mk_req = |branch: &str| PrepareRequest {
            project_title: "No Flip".into(),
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

        // 1. Saving empty scripts repeatedly must keep the unchanged approved goat.json active
        //    every time (never toggling on/off).
        for idx in 1..=3 {
            let ws_empty: ClientFrame = serde_json::from_value(serde_json::json!({
                "type": "update_project",
                "reqId": format!("r-nf-empty-{idx}"),
                "clientRequestId": format!("nf-empty-{idx}"),
                "projectId": project_id,
                "scripts": []
            }))
            .unwrap();
            host.command(ws_empty).await.unwrap();
            let _ = std::fs::remove_file(&marker);
            strict_prepare(&Git::default(), &mk_req(&format!("nf-empty-ok-{idx}")))
                .await
                .expect("repeated scripts: [] saves must keep unchanged goat.json approved");
            assert!(marker.exists());
        }

        // 2. Adding a non-setup script ("Dev") overrides goat.json (GOAT 1 parity): worktree
        //    preparation succeeds without running goat.json, and revokes the setup approval.
        let ws_dev: ClientFrame = serde_json::from_value(serde_json::json!({
            "type": "update_project",
            "reqId": "r-nf-dev",
            "clientRequestId": "nf-dev-1",
            "projectId": project_id,
            "scripts": [{
                "id": "dev",
                "name": "Dev",
                "command": "echo dev",
                "icon": "play",
                "runOnWorktreeCreate": false,
                "async": false
            }]
        }))
        .unwrap();
        host.command(ws_dev).await.unwrap();
        let _ = std::fs::remove_file(&marker);
        strict_prepare(&Git::default(), &mk_req("nf-dev-ok"))
            .await
            .expect("adding Dev script must not brick worktree creation");
        assert!(
            !marker.exists(),
            "goat.json must not run when Dev script is configured"
        );

        // 3. Clearing scripts back to [] after revocation leaves goat.json unapproved across
        //    repeated saves (never silently approving agent/repo edits).
        for idx in 1..=2 {
            let ws_clear: ClientFrame = serde_json::from_value(serde_json::json!({
                "type": "update_project",
                "reqId": format!("r-nf-clear-{idx}"),
                "clientRequestId": format!("nf-clear-{idx}"),
                "projectId": project_id,
                "scripts": []
            }))
            .unwrap();
            host.command(ws_clear).await.unwrap();
            let err = strict_prepare(&Git::default(), &mk_req(&format!("nf-clear-refused-{idx}")))
                .await
                .unwrap_err();
            assert!(
                err.error.contains("not approved"),
                "save #{idx} of scripts: [] after revoke must remain fail-closed: {}",
                err.error
            );
        }

        // 4. Replaying the original create_project request (same clientRequestId) after deliberate
        //    revocation MUST NOT re-seed goat.json (F3).
        host.command(ws_create).await.unwrap();
        let err_after_replay = strict_prepare(&Git::default(), &mk_req("nf-replay-still-revoked"))
            .await
            .unwrap_err();
        assert!(
            err_after_replay.error.contains("not approved"),
            "replayed create_project must never re-seed approval after revocation: {}",
            err_after_replay.error
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn upgrade_from_pre_hotfix_empty_store_backfills_existing_goat_json_projects_once() {
        use crate::projects::{ProjectCreate, Projects, ProjectsOptions};
        use crate::worktree::setup_script::seed_existing_project_approvals_once;
        use goat2_contracts::{ProjectId, ProjectText};

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();

        let root_existing = repo(dir.path(), "upgrade-goat-json");
        let marker_existing = dir.path().join("upgrade-goat-json-ran");
        std::fs::write(
            root_existing.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": format!("echo ok > '{}'", marker_existing.display()),
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root_existing, &["add", "goat.json"]);
        sh(&root_existing, &["commit", "-qm", "add goat.json setup"]);

        // Existing pre-hotfix approved-setup-scripts.json (v1, empty, no goatJsonSeeded marker):
        // simulates a host that ran 8568d031/b7e541df before this hotfix.
        std::fs::write(
            data_dir.join(APPROVED_SETUP_SCRIPTS_FILE),
            "{\n  \"version\": 1\n}\n",
        )
        .unwrap();

        let projects = Projects::open(ProjectsOptions::for_data_dir(&data_dir)).unwrap();
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new("proj-upgrade"),
                title: ProjectText::parse("Upgrade Repo").unwrap(),
                workspace_root: root_existing.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();

        let mk_req = |root: &Path, branch: &str| PrepareRequest {
            project_title: "project".into(),
            project_root: root.to_path_buf(),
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

        // Before upgrade migration runs, preparation is refused fail-closed.
        let before = strict_prepare(&Git::default(), &mk_req(&root_existing, "before-upgrade"))
            .await
            .unwrap_err();
        assert!(before.error.contains("not approved"), "{}", before.error);

        // Upgrade startup runs seed_existing_project_approvals_once -> backfills goat.json ONCE.
        let seeded =
            seed_existing_project_approvals_once(&data_dir, &projects.list(false)).unwrap();
        assert_eq!(
            seeded, 1,
            "upgrade must backfill existing goat.json-only project"
        );

        strict_prepare(&Git::default(), &mk_req(&root_existing, "after-upgrade-ok"))
            .await
            .expect("existing goat.json project must prepare cleanly after upgrade");
        assert!(marker_existing.exists());

        // Later project added (e.g. by Bot MCP) must NOT be seeded on subsequent restarts.
        let root_later = repo(dir.path(), "later-goat-json");
        let marker_later = dir.path().join("later-goat-json-ran");
        std::fs::write(
            root_later.join("goat.json"),
            serde_json::json!({
                "scripts": [{
                    "name": "Setup",
                    "command": format!("echo later > '{}'", marker_later.display()),
                    "runOnWorktreeCreate": true,
                    "async": false
                }]
            })
            .to_string(),
        )
        .unwrap();
        sh(&root_later, &["add", "goat.json"]);
        sh(&root_later, &["commit", "-qm", "add later goat.json"]);
        projects
            .create(ProjectCreate {
                project_id: ProjectId::new("proj-later"),
                title: ProjectText::parse("Later Repo").unwrap(),
                workspace_root: root_later.display().to_string(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key: None,
            })
            .unwrap();

        let seeded_again =
            seed_existing_project_approvals_once(&data_dir, &projects.list(false)).unwrap();
        assert_eq!(seeded_again, 0, "backfill must run strictly once per host");

        let later_refused = strict_prepare(&Git::default(), &mk_req(&root_later, "later-refused"))
            .await
            .unwrap_err();
        assert!(
            later_refused.error.contains("not approved"),
            "subsequent restart must never auto-approve later-added goat.json projects: {}",
            later_refused.error
        );
        assert!(!marker_later.exists());
    }
}

mod cwd_resolver_tests {
    use super::super::wiring::{WorktreeCwdError, resolve_existing_thread_cwd};
    use goat2_contracts::{ThreadCard, ThreadEnvMode, ThreadWorkspace, WorktreePreparation};

    fn card_with_workspace(workspace: ThreadWorkspace) -> ThreadCard {
        let mut card: ThreadCard = serde_json::from_value(serde_json::json!({
            "id": "t-cwd",
            "kind": "user",
            "title": "cwd test",
            "status": "idle",
            "engine": {
                "providerInstanceId": "codex",
                "modelSelection": {
                    "instanceId": "codex",
                    "model": "gpt-5"
                },
                "runtimeMode": "auto",
                "cwd": workspace.root
            },
            "engineRef": null,
            "epoch": "ep-1",
            "followUpMode": "steer",
            "appliedSeq": 1,
            "cardSeq": 1,
            "children": { "running": 0, "total": 0 },
            "botId": null,
            "needsYou": null,
            "parent": null,
            "projectId": null,
            "latestAnswerExcerpt": "",
            "archivedAt": null,
            "updatedAt": "2026-12-03T05:00:00Z"
        }))
        .unwrap();
        card.workspace = Some(workspace);
        card.effective_cwd = card.resolved_cwd_option();
        card
    }

    #[test]
    fn resolve_existing_thread_cwd_fails_closed_for_preparing_and_failed_worktrees() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        let wt = dir.path().join("wt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        let root_s = root.to_string_lossy().into_owned();
        let wt_s = wt.to_string_lossy().into_owned();

        // Preparing worktree without path -> WorktreePreparing (never root).
        let prep_no_path = card_with_workspace(ThreadWorkspace {
            mode: ThreadEnvMode::Worktree,
            root: root_s.clone(),
            worktree_path: None,
            branch: None,
            base_ref: Some("HEAD".into()),
            managed: true,
            preparation: Some(WorktreePreparation::Preparing),
            note: None,
            repository: None,
            same_repository: None,
        });
        assert_eq!(prep_no_path.effective_cwd, None);
        assert_eq!(
            resolve_existing_thread_cwd(&prep_no_path),
            Err(WorktreeCwdError::WorktreePreparing)
        );

        // Preparing existing-worktree adoption with a pre-filled directory -> still WorktreePreparing.
        let prep_existing = card_with_workspace(ThreadWorkspace {
            mode: ThreadEnvMode::Worktree,
            root: root_s.clone(),
            worktree_path: Some(wt_s.clone()),
            branch: Some("feat".into()),
            base_ref: None,
            managed: false,
            preparation: Some(WorktreePreparation::Preparing),
            note: None,
            repository: None,
            same_repository: None,
        });
        assert_eq!(prep_existing.effective_cwd, None);
        assert_eq!(
            resolve_existing_thread_cwd(&prep_existing),
            Err(WorktreeCwdError::WorktreePreparing)
        );

        // Failed worktree preparation even with a recorded path -> WorktreeMissing (fails closed).
        let failed = card_with_workspace(ThreadWorkspace {
            mode: ThreadEnvMode::Worktree,
            root: root_s.clone(),
            worktree_path: Some(wt_s.clone()),
            branch: Some("feat".into()),
            base_ref: None,
            managed: true,
            preparation: Some(WorktreePreparation::Failed),
            note: None,
            repository: None,
            same_repository: None,
        });
        assert_eq!(failed.effective_cwd, None);
        assert_eq!(
            resolve_existing_thread_cwd(&failed),
            Err(WorktreeCwdError::WorktreeMissing { path: wt_s.clone() })
        );

        // Ready worktree -> resolves to the worktree directory.
        let ready = card_with_workspace(ThreadWorkspace {
            mode: ThreadEnvMode::Worktree,
            root: root_s.clone(),
            worktree_path: Some(wt_s.clone()),
            branch: Some("feat".into()),
            base_ref: Some("HEAD".into()),
            managed: true,
            preparation: Some(WorktreePreparation::Ready),
            note: None,
            repository: None,
            same_repository: None,
        });
        assert_eq!(ready.effective_cwd.as_deref(), Some(wt_s.as_str()));
        assert_eq!(resolve_existing_thread_cwd(&ready), Ok(wt_s));

        // Local thread -> resolves to root.
        let local = card_with_workspace(ThreadWorkspace {
            mode: ThreadEnvMode::Local,
            root: root_s.clone(),
            worktree_path: None,
            branch: Some("main".into()),
            base_ref: None,
            managed: false,
            preparation: None,
            note: None,
            repository: None,
            same_repository: None,
        });
        assert_eq!(local.effective_cwd.as_deref(), Some(root_s.as_str()));
        assert_eq!(resolve_existing_thread_cwd(&local), Ok(root_s));
    }
}
