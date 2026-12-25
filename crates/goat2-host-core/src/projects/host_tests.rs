//! Host tests for the projects module. Cases lifted from v1 @ 916b5ccc1b2 cite their v1 test.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::Utc;
use goat2_contracts::{ProjectId, ProjectText, ThreadId};
#[cfg(unix)]
use goat2_contracts::{ProjectScript, ThreadEnvMode, ThreadEnvModeKnown};
use serde_json::json;

use super::*;

struct Env {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    repos: PathBuf,
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let repos = tmp.path().join("repos");
    std::fs::create_dir_all(&repos).unwrap();
    Env {
        data,
        repos,
        _tmp: tmp,
    }
}

impl Env {
    fn options(&self) -> ProjectsOptions {
        ProjectsOptions {
            path: self.data.join(PROJECTS_FILE_NAME),
            home: Some(self.repos.clone()),
            fsync: false,
        }
    }
    fn open(&self) -> Projects {
        Projects::open(self.options()).unwrap()
    }
    fn repo(&self, name: &str) -> PathBuf {
        let dir = self.repos.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}

fn pid(id: &str) -> ProjectId {
    ProjectId::new(id)
}

fn text(s: &str) -> ProjectText {
    ProjectText::parse(s).unwrap()
}

fn create(id: &str, root: &Path) -> ProjectCreate {
    ProjectCreate {
        project_id: pid(id),
        title: text(id),
        workspace_root: root.display().to_string(),
        create_workspace_root_if_missing: false,
        scripts: None,
        key: None,
    }
}

#[derive(Default)]
struct FakeThreads {
    ids: Vec<ThreadId>,
    deleted: Mutex<Vec<ThreadId>>,
    fail_on: Option<ThreadId>,
}

impl ProjectThreads for FakeThreads {
    fn thread_ids(&self, _: &ProjectId) -> Result<Vec<ThreadId>, String> {
        Ok(self
            .ids
            .iter()
            .filter(|id| !self.deleted.lock().unwrap().contains(id))
            .cloned()
            .collect())
    }
    fn delete_thread(&self, _: &ProjectId, id: &ThreadId) -> Result<(), String> {
        if self.fail_on.as_ref() == Some(id) {
            return Err("thread is running".into());
        }
        self.deleted.lock().unwrap().push(id.clone());
        Ok(())
    }
}

/// Forced delete cascades through ProjectThreads::delete_thread and soft-deletes the project;
/// unforced delete with threads is refused with project_not_empty.
#[test]
fn a_forced_delete_with_threads_cascades_and_unforced_is_not_empty() {
    use super::frames::{FrameAnswer, ProjectFrame};
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    let threads = FakeThreads {
        ids: vec![ThreadId::new("t1")],
        ..FakeThreads::default()
    };
    let unforced = json!({"type":"delete_project","reqId":"r","clientRequestId":"k-false","projectId":"p1","force":false});
    let err = ProjectFrame::decode(&unforced)
        .unwrap()
        .unwrap()
        .run(&projects, &threads)
        .unwrap_err();
    assert_eq!(err.reason, "project_not_empty");
    assert!(projects.get(&pid("p1"), false).is_some());
    assert!(threads.deleted.lock().unwrap().is_empty());

    let forced = json!({"type":"delete_project","reqId":"r","clientRequestId":"k-true","projectId":"p1","force":true});
    let answer = ProjectFrame::decode(&forced)
        .unwrap()
        .unwrap()
        .run(&projects, &threads)
        .unwrap();
    match answer {
        FrameAnswer::Project(p) => assert!(p.deleted_at.is_some()),
        other => panic!("expected Project answer, got {other:?}"),
    }
    assert!(projects.get(&pid("p1"), false).is_none());
    assert_eq!(*threads.deleted.lock().unwrap(), vec![ThreadId::new("t1")]);
}

/// Review r2 P2: a forced delete checks its key's receipt before the thread capability check.
#[test]
fn a_forced_delete_reusing_a_used_key_is_a_conflict_not_unavailable() {
    use super::frames::ProjectFrame;
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    let none = FakeThreads::default();
    let frame = |force: bool| json!({"type":"delete_project","reqId":"r","clientRequestId":"kd","projectId":"p1","force":force});
    ProjectFrame::decode(&frame(false))
        .unwrap()
        .unwrap()
        .run(&projects, &none)
        .unwrap();
    let threads = FakeThreads {
        ids: vec![ThreadId::new("t1")],
        ..FakeThreads::default()
    };
    let err = ProjectFrame::decode(&frame(true))
        .unwrap()
        .unwrap()
        .run(&projects, &threads)
        .unwrap_err();
    assert_eq!(err.reason, "idempotency_conflict");
}

/// A thread delete failure during forced cascade answers project_operation and leaves the project live.
#[test]
fn a_thread_delete_failure_during_forced_delete_answers_project_operation() {
    use super::frames::ProjectFrame;
    struct FailingThreadDelete(std::sync::atomic::AtomicUsize);
    impl ProjectThreads for FailingThreadDelete {
        fn thread_ids(&self, _: &ProjectId) -> Result<Vec<ThreadId>, String> {
            if self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                Ok(vec![ThreadId::new("t-fail")])
            } else {
                Ok(vec![])
            }
        }
        fn delete_thread(&self, _: &ProjectId, _: &ThreadId) -> Result<(), String> {
            Err("simulated thread delete failure".into())
        }
    }
    let env = env();
    let projects = env.open();
    projects.create(create("p1", &env.repo("a"))).unwrap();
    let frame = json!({"type":"delete_project","reqId":"r","clientRequestId":"kl","projectId":"p1","force":true});
    let err = ProjectFrame::decode(&frame)
        .unwrap()
        .unwrap()
        .run(&projects, &FailingThreadDelete(Default::default()))
        .unwrap_err();
    assert_eq!(err.reason, "project_operation");
    assert!(projects.get(&pid("p1"), false).is_some());
}

#[test]
fn open_project_folder_on_a_missing_root_answers_workspace_root_not_found() {
    use super::frames::ProjectFrame;
    struct NoThreads;
    impl ProjectThreads for NoThreads {
        fn thread_ids(&self, _: &ProjectId) -> Result<Vec<ThreadId>, String> {
            Ok(vec![])
        }
        fn delete_thread(&self, _: &ProjectId, _: &ThreadId) -> Result<(), String> {
            Ok(())
        }
    }
    let env = env();
    let projects = env.open();
    let missing = env.repos.join("missing");
    let frame = json!({"type":"open_project_folder","reqId":"r","clientRequestId":"kl","workspaceRoot":missing.to_string_lossy()});
    let err = ProjectFrame::decode(&frame)
        .unwrap()
        .unwrap()
        .run(&projects, &NoThreads)
        .unwrap_err();
    assert_eq!(err.code, goat2_contracts::AgentSurfaceErrorCode::NotFound);
    assert_eq!(err.reason, "workspace_root_not_found");

    let file_root = env.repos.join("a-file");
    std::fs::write(&file_root, b"x").unwrap();
    let frame = json!({"type":"open_project_folder","reqId":"r","clientRequestId":"kl","workspaceRoot":file_root.to_string_lossy()});
    let err = ProjectFrame::decode(&frame)
        .unwrap()
        .unwrap()
        .run(&projects, &NoThreads)
        .unwrap_err();
    assert_eq!(err.reason, "project_operation");
}

#[test]
fn script_selectors_output_tail_bounds_and_restart_recovery_match_v1() {
    use super::scripts::{
        OBSERVED_CHECK_OUTPUT_TAIL_CHARS, OBSERVED_CHECK_OUTPUT_TAIL_LINES,
        OBSERVED_CHECKS_FILE_NAME, ObservedCheckStatus, ProjectScripts, append_output_tail,
        check_project_script, settle_project_script,
    };
    use goat2_contracts::{ProjectScript, ProjectScriptIcon, ProjectScriptIconKnown, RunId};

    let mk = |id: &str, settle: Option<bool>, check: Option<bool>| ProjectScript {
        id: ProjectText::parse(id).unwrap(),
        name: ProjectText::parse(id).unwrap(),
        command: ProjectText::parse("echo ok").unwrap(),
        icon: ProjectScriptIcon::from(ProjectScriptIconKnown::Play),
        run_on_worktree_create: false,
        run_on_settle: settle,
        stop_on_settle: None,
        run_as_check: check,
        check_in_shared_checkout: None,
        run_async: None,
        preview_url: None,
        auto_open_preview: None,
    };
    let scripts = vec![
        mk("plain", None, None),
        mk("settle-1", Some(true), None),
        mk("settle-2", Some(true), None),
        mk("check-1", None, Some(true)),
    ];
    assert_eq!(
        settle_project_script(&scripts).unwrap().id.as_str(),
        "settle-1"
    );
    assert_eq!(
        check_project_script(&scripts).unwrap().id.as_str(),
        "check-1"
    );

    // Line cap = 40.
    let mut lines = Vec::new();
    for i in 0..60 {
        append_output_tail(&mut lines, format!("line-{i}"));
    }
    assert_eq!(lines.len(), OBSERVED_CHECK_OUTPUT_TAIL_LINES);
    assert_eq!(lines.first().unwrap(), "line-20");
    assert_eq!(lines.last().unwrap(), "line-59");

    // Char cap = 4000 (keeps at least 1 line).
    let mut wide = Vec::new();
    for i in 0..10 {
        append_output_tail(&mut wide, format!("{i}:{}", "x".repeat(1000)));
    }
    let total: usize = wide.iter().map(|s| s.encode_utf16().count() + 1).sum();
    assert!(total <= OBSERVED_CHECK_OUTPUT_TAIL_CHARS);
    assert_eq!(wide.len(), 3);

    // Stale running entry on disk becomes interrupted on open.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(OBSERVED_CHECKS_FILE_NAME),
        json!({
            "version": 1,
            "entries": [{
                "threadId": "t1",
                "runId": "r1",
                "check": {
                    "status": "running",
                    "command": "cargo test",
                    "exitCode": null,
                    "durationMs": null,
                    "at": "2026-12-01T00:00:00.000Z"
                }
            }]
        })
        .to_string(),
    )
    .unwrap();
    let recovered = ProjectScripts::open(dir.path());
    let state = recovered.read_observed_check_state(&ThreadId::new("t1"), &RunId::new("r1"));
    assert!(!state.pending);
    assert_eq!(
        state.check.unwrap().status,
        ObservedCheckStatus::Interrupted
    );
}

fn git_cmd(cwd: &Path, args: &[&str]) -> String {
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

fn make_remote_and_clone(dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let seed = dir.join("seed");
    std::fs::create_dir_all(&seed).unwrap();
    git_cmd(&seed, &["init", "-q", "-b", "main"]);
    std::fs::write(seed.join("README.md"), "initial\n").unwrap();
    git_cmd(&seed, &["add", "."]);
    git_cmd(&seed, &["commit", "-q", "-m", "init"]);

    let remote = dir.join("remote.git");
    git_cmd(
        dir,
        &[
            "clone",
            "-q",
            "--bare",
            seed.to_str().unwrap(),
            remote.to_str().unwrap(),
        ],
    );

    let clone = dir.join("clone");
    git_cmd(
        dir,
        &[
            "clone",
            "-q",
            remote.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );

    let pusher = dir.join("pusher");
    git_cmd(
        dir,
        &[
            "clone",
            "-q",
            remote.to_str().unwrap(),
            pusher.to_str().unwrap(),
        ],
    );
    (remote, clone, pusher)
}

#[tokio::test]
async fn auto_pull_handles_disabled_dirty_fast_forward_diverged_detached_and_no_upstream() {
    use crate::worktree::git::Git;

    let tmp = tempfile::tempdir().unwrap();
    let (_remote, clone, pusher) = make_remote_and_clone(tmp.path());
    let data = tmp.path().join("data");
    let projects = Projects::open(ProjectsOptions {
        path: data.join(PROJECTS_FILE_NAME),
        home: Some(tmp.path().to_path_buf()),
        fsync: false,
    })
    .unwrap();
    let mut project = projects.create(create("p-ap", &clone)).unwrap();
    let git = Git::default();

    // 1. Disabled skips without touching git.
    assert_eq!(
        run_auto_pull_for_project(&git, &project).await,
        AutoPullOutcome::Disabled
    );

    // Enable auto_pull.
    project = projects
        .update(ProjectPatch {
            auto_pull: Some(true),
            ..ProjectPatch::new(pid("p-ap"))
        })
        .unwrap();

    // 2. Up-to-date checkout returns UpToDate.
    let head0 = git_cmd(&clone, &["rev-parse", "HEAD"]);
    assert_eq!(
        run_auto_pull_for_project(&git, &project).await,
        AutoPullOutcome::UpToDate {
            head_oid: head0.clone()
        }
    );

    // Push a new remote commit.
    std::fs::write(pusher.join("REMOTE.txt"), "from-remote\n").unwrap();
    git_cmd(&pusher, &["add", "."]);
    git_cmd(&pusher, &["commit", "-q", "-m", "remote update"]);
    git_cmd(&pusher, &["push", "-q", "origin", "main"]);
    let remote_head1 = git_cmd(&pusher, &["rev-parse", "HEAD"]);

    // 3. Dirty checkout skips safely and preserves local edits.
    std::fs::write(clone.join("README.md"), "local-uncommitted\n").unwrap();
    assert_eq!(
        run_auto_pull_for_project(&git, &project).await,
        AutoPullOutcome::SkippedDirty
    );
    assert_eq!(
        std::fs::read_to_string(clone.join("README.md")).unwrap(),
        "local-uncommitted\n"
    );
    assert_eq!(git_cmd(&clone, &["rev-parse", "HEAD"]), head0);

    // Restore clean working tree.
    git_cmd(&clone, &["checkout", "--", "README.md"]);

    // 4. Clean checkout fast-forwards to the new remote commit.
    assert_eq!(
        run_auto_pull_for_project(&git, &project).await,
        AutoPullOutcome::FastForwarded {
            old_oid: head0,
            new_oid: remote_head1.clone(),
        }
    );
    assert_eq!(
        std::fs::read_to_string(clone.join("REMOTE.txt")).unwrap(),
        "from-remote\n"
    );
    assert_eq!(git_cmd(&clone, &["rev-parse", "HEAD"]), remote_head1);

    // 5a. Local commit strictly ahead of upstream returns AheadOfUpstream without modifying HEAD.
    std::fs::write(clone.join("AHEAD_L.txt"), "local-ahead\n").unwrap();
    git_cmd(&clone, &["add", "."]);
    git_cmd(&clone, &["commit", "-q", "-m", "local ahead"]);
    let local_ahead_oid = git_cmd(&clone, &["rev-parse", "HEAD"]);
    assert_eq!(
        run_auto_pull_for_project(&git, &project).await,
        AutoPullOutcome::AheadOfUpstream {
            local_oid: local_ahead_oid.clone(),
            remote_oid: remote_head1.clone(),
        }
    );
    assert_eq!(git_cmd(&clone, &["rev-parse", "HEAD"]), local_ahead_oid);

    // 5b. Diverged history skips safely without creating merge commits.
    std::fs::write(pusher.join("DIVERGE_R.txt"), "remote\n").unwrap();
    git_cmd(&pusher, &["add", "."]);
    git_cmd(&pusher, &["commit", "-q", "-m", "remote diverge"]);
    git_cmd(&pusher, &["push", "-q", "origin", "main"]);
    let remote_head2 = git_cmd(&pusher, &["rev-parse", "HEAD"]);

    std::fs::write(clone.join("DIVERGE_L.txt"), "local\n").unwrap();
    git_cmd(&clone, &["add", "."]);
    git_cmd(&clone, &["commit", "-q", "-m", "local diverge"]);
    let local_head2 = git_cmd(&clone, &["rev-parse", "HEAD"]);

    assert_eq!(
        run_auto_pull_for_project(&git, &project).await,
        AutoPullOutcome::SkippedDiverged {
            local_oid: local_head2.clone(),
            remote_oid: remote_head2,
        }
    );
    assert_eq!(git_cmd(&clone, &["rev-parse", "HEAD"]), local_head2);
    assert!(!clone.join("DIVERGE_R.txt").exists());

    // 6. Branch without upstream skips cleanly.
    git_cmd(&clone, &["checkout", "-q", "-b", "local-only"]);
    assert_eq!(
        run_auto_pull_for_project(&git, &project).await,
        AutoPullOutcome::SkippedNoUpstream
    );

    // 7. Detached HEAD skips cleanly.
    git_cmd(&clone, &["checkout", "-q", "--detach", "HEAD"]);
    assert_eq!(
        run_auto_pull_for_project(&git, &project).await,
        AutoPullOutcome::SkippedDetachedHead
    );

    // 8. Non-git directory skips cleanly.
    let plain = tmp.path().join("plain-dir");
    std::fs::create_dir_all(&plain).unwrap();
    let mut plain_proj = projects.create(create("p-plain", &plain)).unwrap();
    plain_proj.auto_pull = Some(true);
    assert_eq!(
        run_auto_pull_for_project(&git, &plain_proj).await,
        AutoPullOutcome::SkippedNotGitRepo
    );

    // 9. Archived project skips cleanly.
    let mut archived = project.clone();
    archived.archived_at = Some(Utc::now().to_rfc3339());
    assert_eq!(
        run_auto_pull_for_project(&git, &archived).await,
        AutoPullOutcome::SkippedDeletedOrArchived
    );
}

#[tokio::test]
async fn sweep_auto_pull_and_project_id_helper_work_through_host() {
    let tmp = tempfile::tempdir().unwrap();
    let (_remote, clone, pusher) = make_remote_and_clone(tmp.path());
    let data = tmp.path().join("host-data");
    std::fs::create_dir_all(&data).unwrap();
    let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
    let mut opts =
        crate::core::HostOptions::new(data.clone(), 1, "t".into(), clone.display().to_string());
    opts.auto_pull_sweep = None;
    let host = crate::core::Host::open(
        opts,
        std::sync::Arc::new(store),
        std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let projects = host.inner.forge.projects().as_ref().unwrap();
    projects.create(create("p-sweep", &clone)).unwrap();
    projects
        .update(ProjectPatch {
            auto_pull: Some(true),
            ..ProjectPatch::new(pid("p-sweep"))
        })
        .unwrap();

    let old_oid = git_cmd(&clone, &["rev-parse", "HEAD"]);
    std::fs::write(pusher.join("SWEEP.txt"), "swept\n").unwrap();
    git_cmd(&pusher, &["add", "."]);
    git_cmd(&pusher, &["commit", "-q", "-m", "sweep commit"]);
    git_cmd(&pusher, &["push", "-q", "origin", "main"]);
    let new_oid = git_cmd(&pusher, &["rev-parse", "HEAD"]);

    let results = sweep_auto_pull(&host).await;
    assert_eq!(
        results,
        vec![(
            pid("p-sweep"),
            AutoPullOutcome::FastForwarded {
                old_oid,
                new_oid: new_oid.clone(),
            }
        )]
    );
    assert_eq!(
        run_auto_pull_for_project_id(&host, &pid("p-sweep")).await,
        Some(AutoPullOutcome::UpToDate { head_oid: new_oid })
    );
    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn stop_on_settle_terminates_marked_processes_and_respects_worktree_sharing_guard() {
    use std::time::{Duration as StdDuration, Instant};

    use goat2_contracts::{
        EngineConfig, FollowUpMode, ModelSelection, ProjectScriptIcon, ProjectScriptIconKnown,
        RuntimeMode, SettledOverride, ThreadChanged, ThreadCreated, ThreadKind, ThreadWorkspace,
        WorktreePreparation,
    };

    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("host-data");
    let repo_dir = tmp.path().join("repo");
    let wt_dir = tmp.path().join("wt-1");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&repo_dir).unwrap();
    std::fs::create_dir_all(&wt_dir).unwrap();

    let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
    let host = crate::core::Host::open(
        crate::core::HostOptions::new(data.clone(), 1, "t".into(), repo_dir.display().to_string()),
        std::sync::Arc::new(store),
        std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let mk_script = |id: &str, stop_on_settle: Option<bool>| ProjectScript {
        id: ProjectText::parse(id).unwrap(),
        name: ProjectText::parse(id).unwrap(),
        command: ProjectText::parse("sleep 60").unwrap(),
        icon: ProjectScriptIcon::from(ProjectScriptIconKnown::Play),
        run_on_worktree_create: false,
        run_on_settle: None,
        stop_on_settle,
        run_as_check: None,
        check_in_shared_checkout: None,
        run_async: None,
        preview_url: None,
        auto_open_preview: None,
    };
    let scripts = vec![
        mk_script("dev-server", Some(true)),
        mk_script("keep-alive", Some(false)),
    ];
    assert_eq!(stop_on_settle_scripts(&scripts).len(), 1);
    assert_eq!(
        stop_on_settle_scripts(&scripts)[0].id.as_str(),
        "dev-server"
    );

    let projects = host.inner.forge.projects().as_ref().unwrap();
    let mut create_input = create("p-stop", &repo_dir);
    create_input.scripts = Some(scripts);
    projects.create(create_input).unwrap();

    let make_thread = |id: &str| {
        let tid = ThreadId::new(id);
        let ws = ThreadWorkspace {
            mode: ThreadEnvMode::from(ThreadEnvModeKnown::Worktree),
            root: repo_dir.display().to_string(),
            worktree_path: Some(wt_dir.display().to_string()),
            branch: Some("feat/stop".into()),
            base_ref: Some("main".into()),
            managed: true,
            preparation: Some(WorktreePreparation::Ready),
            note: None,
            repository: None,
            same_repository: None,
        };
        host.create(
            &tid,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: id.into(),
                project_id: Some(pid("p-stop")),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: Some(ws),
                client_request_id: None,
                request_hash: None,
                engine: EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "fake".into(),
                    model_selection: ModelSelection {
                        instance_id: "fake".into(),
                        model: "m".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: wt_dir.display().to_string(),
                },
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
        tid
    };

    let t1 = make_thread("thr-stop-1");
    let t2 = make_thread("thr-stop-2");

    let wait_ready = |ready_path: &Path| {
        let start = Instant::now();
        while !ready_path.exists() {
            assert!(
                start.elapsed() < StdDuration::from_secs(10),
                "child did not signal readiness at {}",
                ready_path.display()
            );
            std::thread::sleep(StdDuration::from_millis(20));
        }
    };

    let ready_stop = tmp.path().join("stop.ready");
    let ready_keep = tmp.path().join("keep.ready");
    let stop_handle = host
        .inner
        .forge
        .project_scripts()
        .spawn_tracked_script(
            host.inner.forge.project_scripts().script_epochs(&t1),
            t1.clone(),
            wt_dir.display().to_string(),
            "dev-server",
            Path::new("/bin/sh"),
            &format!("echo ready > '{}'; exec sleep 60", ready_stop.display()),
            &repo_dir,
            true,
        )
        .await
        .unwrap();
    let keep_handle = host
        .inner
        .forge
        .project_scripts()
        .spawn_tracked_script(
            host.inner.forge.project_scripts().script_epochs(&t1),
            t1.clone(),
            wt_dir.display().to_string(),
            "keep-alive",
            Path::new("/bin/sh"),
            &format!("echo ready > '{}'; exec sleep 60", ready_keep.display()),
            &repo_dir,
            false,
        )
        .await
        .unwrap();
    wait_ready(&ready_stop);
    wait_ready(&ready_keep);
    assert!(!stop_handle.is_reaped());
    assert!(!keep_handle.is_reaped());

    // Settle t1 while t2 is still unsettled on the same worktree -> sharing guard protects both!
    let settled_at_1 = Utc::now().to_rfc3339();
    host.append(
        &t1,
        vec![goat2_contracts::LogEvent::ThreadChanged(Box::new(
            ThreadChanged {
                settled_override: Some(Some(SettledOverride::Settled)),
                settled_at: Some(Some(settled_at_1)),
                ..Default::default()
            },
        ))],
    )
    .unwrap();
    super::scripts::run_settle_script_for_thread(&host, &t1).await;
    assert!(
        !stop_handle.is_reaped(),
        "sharing guard must keep stop_on_settle process running while t2 is unsettled"
    );
    assert!(!keep_handle.is_reaped());

    // Now settle t2 so no unsettled thread remains on wt_dir.
    let settled_at_2 = Utc::now().to_rfc3339();
    host.append(
        &t2,
        vec![goat2_contracts::LogEvent::ThreadChanged(Box::new(
            ThreadChanged {
                settled_override: Some(Some(SettledOverride::Settled)),
                settled_at: Some(Some(settled_at_2)),
                ..Default::default()
            },
        ))],
    )
    .unwrap();
    super::scripts::run_settle_script_for_thread(&host, &t2).await;

    assert!(
        stop_handle.is_reaped(),
        "stop_on_settle process must be terminated and reaped on settle"
    );
    assert!(
        !keep_handle.is_reaped(),
        "stop_on_settle: false process must remain untouched"
    );

    // Cleanly terminate and reap keep_handle before finishing test.
    assert!(keep_handle.stop_and_reap().await);
    assert!(keep_handle.is_reaped());
    assert_eq!(
        host.inner.forge.project_scripts().reap_finished_scripts(),
        1
    );
    assert!(
        host.inner
            .forge
            .project_scripts()
            .running_scripts()
            .is_empty()
    );

    // An already-exited tracked script is reaped and NOT signaled (no PID-reuse kill!).
    let exited_ready = tmp.path().join("exited.ready");
    let exited_handle = host
        .inner
        .forge
        .project_scripts()
        .spawn_tracked_script(
            host.inner.forge.project_scripts().script_epochs(&t2),
            t2.clone(),
            wt_dir.display().to_string(),
            "short-lived",
            Path::new("/bin/sh"),
            &format!("echo done > '{}'; exit 0", exited_ready.display()),
            &repo_dir,
            true,
        )
        .await
        .unwrap();
    wait_ready(&exited_ready);
    // Wait (bounded, cross-platform POSIX WNOWAIT) until the short-lived child has exited
    // without reaping it yet, so stop_scripts_on_settle itself must detect exit and send 0 signals.
    exited_handle
        .wait_exited_unreaped(StdDuration::from_secs(5))
        .await;

    let signaled = host
        .inner
        .forge
        .project_scripts()
        .stop_scripts_on_settle(
            &t2,
            &wt_dir.display().to_string(),
            &std::collections::HashSet::new(),
        )
        .await;
    assert_eq!(
        signaled, 0,
        "already-exited tracked child must be reaped without sending any signal"
    );
    assert!(exited_handle.is_reaped());
    assert!(
        host.inner
            .forge
            .project_scripts()
            .running_scripts()
            .is_empty()
    );

    host.shutdown().await;
}

#[tokio::test]
async fn auto_pull_wired_into_host_startup_and_project_update() {
    let tmp = tempfile::tempdir().unwrap();
    let git_ok = |dir: &Path, args: &[&str]| {
        let out = goat2_host_testkit::git()
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };

    let origin = tmp.path().join("origin.git");
    std::fs::create_dir_all(&origin).unwrap();
    git_ok(&origin, &["init", "--bare", "-q", "-b", "main"]);

    let seed = tmp.path().join("seed");
    git_ok(
        tmp.path(),
        &["clone", "-q", origin.to_str().unwrap(), "seed"],
    );
    std::fs::write(seed.join("README.md"), "v1\n").unwrap();
    git_ok(&seed, &["add", "."]);
    git_ok(&seed, &["commit", "-q", "-m", "v1"]);
    git_ok(&seed, &["push", "-q", "-u", "origin", "main"]);

    // Two working clones: `startup_repo` has auto_pull=true before Host::start;
    // `reactive_repo` starts with auto_pull=false and is flipped to true after Host::start.
    let startup_repo = tmp.path().join("startup-repo");
    let reactive_repo = tmp.path().join("reactive-repo");
    git_ok(
        tmp.path(),
        &["clone", "-q", origin.to_str().unwrap(), "startup-repo"],
    );
    git_ok(
        tmp.path(),
        &["clone", "-q", origin.to_str().unwrap(), "reactive-repo"],
    );

    // Push a newer commit to origin from seed.
    std::fs::write(seed.join("README.md"), "v2\n").unwrap();
    git_ok(&seed, &["add", "."]);
    git_ok(&seed, &["commit", "-q", "-m", "v2"]);
    git_ok(&seed, &["push", "-q", "origin", "main"]);
    let expected_oid = git_ok(&seed, &["rev-parse", "HEAD"]);
    assert_ne!(git_ok(&startup_repo, &["rev-parse", "HEAD"]), expected_oid);
    assert_ne!(git_ok(&reactive_repo, &["rev-parse", "HEAD"]), expected_oid);

    let data = tmp.path().join("data");
    let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
    let opts = crate::core::HostOptions::new(
        data.clone(),
        1,
        "t".into(),
        startup_repo.display().to_string(),
    );
    let host = crate::core::Host::open(
        opts,
        std::sync::Arc::new(store),
        std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(&data).unwrap(),
    )
    .unwrap();

    let projects = host.inner.forge.projects().as_ref().unwrap();
    projects
        .create(create("p-auto-startup", &startup_repo))
        .unwrap();
    let mut enable_startup = ProjectPatch::new(pid("p-auto-startup"));
    enable_startup.auto_pull = Some(true);
    projects.update(enable_startup).unwrap();

    projects
        .create(create("p-auto-reactive", &reactive_repo))
        .unwrap();

    // Starting the host runs the startup auto_pull sweep automatically.
    host.start(&[]).await.unwrap();

    let wait_head = |repo: &Path| {
        let repo = repo.to_path_buf();
        let expected = expected_oid.clone();
        async move {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                if git_ok(&repo, &["rev-parse", "HEAD"]) == expected {
                    return true;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            false
        }
    };

    assert!(
        wait_head(&startup_repo).await,
        "Host::start must auto-pull projects with auto_pull == Some(true)"
    );
    assert_ne!(
        git_ok(&reactive_repo, &["rev-parse", "HEAD"]),
        expected_oid,
        "project with auto_pull == Some(false) must remain untouched"
    );

    // Enabling auto_pull via Projects::update wakes the reactive watcher and pulls automatically.
    let mut enable_reactive = ProjectPatch::new(pid("p-auto-reactive"));
    enable_reactive.auto_pull = Some(true);
    projects.update(enable_reactive).unwrap();

    assert!(
        wait_head(&reactive_repo).await,
        "updating a project to auto_pull == Some(true) must trigger auto-pull automatically"
    );

    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn run_project_script_wires_stop_on_settle_and_goat_scratch() {
    use goat2_contracts::{
        EngineConfig, FollowUpMode, ModelSelection, ProjectScript, ProjectScriptIconKnown,
        RuntimeMode, ThreadCreated, ThreadEnvMode, ThreadKind, ThreadWorkspace,
    };

    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let repo_dir = tmp.path().join("repo");
    let wt_dir = tmp.path().join("wt");
    std::fs::create_dir_all(&repo_dir).unwrap();
    std::fs::create_dir_all(&wt_dir).unwrap();

    let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
    let mut opts =
        crate::core::HostOptions::new(data.clone(), 1, "t".into(), repo_dir.display().to_string());
    opts.project_script_shell = Some(PathBuf::from("/bin/sh"));
    let host = crate::core::Host::open(
        opts,
        std::sync::Arc::new(store),
        std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let ready_file = tmp.path().join("dev-server.ready");
    let dev_cmd = format!(
        "printf '%s\\n' \"$GOAT_SCRATCH\" > '{}'; exec sleep 60",
        ready_file.display()
    );
    let dev_script = ProjectScript {
        id: ProjectText::parse("dev").unwrap(),
        name: ProjectText::parse("Dev Server").unwrap(),
        command: ProjectText::parse(&dev_cmd).unwrap(),
        icon: ProjectScriptIconKnown::Play.into(),
        run_on_worktree_create: false,
        run_on_settle: None,
        stop_on_settle: Some(true),
        run_as_check: None,
        check_in_shared_checkout: None,
        run_async: None,
        preview_url: None,
        auto_open_preview: None,
    };
    let mut create_input = create("p-run-script", &repo_dir);
    create_input.scripts = Some(vec![dev_script]);
    host.inner
        .forge
        .projects()
        .as_ref()
        .unwrap()
        .create(create_input)
        .unwrap();

    let tid = ThreadId::new("thr-run-script");
    host.create(
        &tid,
        ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: "Run Script Thread".into(),
            project_id: Some(pid("p-run-script")),
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: Some(ThreadWorkspace {
                mode: ThreadEnvMode::Worktree,
                root: repo_dir.display().to_string(),
                worktree_path: Some(wt_dir.display().to_string()),
                branch: Some("feat/dev".into()),
                base_ref: Some("main".into()),
                managed: true,
                preparation: None,
                note: None,
                repository: None,
                same_repository: None,
            }),
            client_request_id: None,
            request_hash: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "m".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: wt_dir.display().to_string(),
            },
            follow_up_mode: FollowUpMode::Steer,
            bot_work_kind: None,
            google_workspace_connectors: None,
        },
    )
    .unwrap();

    // Production path: Host::run_project_script spawns and tracks with stop_on_settle=true.
    let handle = host.run_project_script(&tid, "dev").await.unwrap();

    // Follow AGENTS.md fake-child rule: wait for the child to prove it started via ready_file.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if std::fs::read_to_string(&ready_file).is_ok_and(|s| s.ends_with('\n')) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }
    let captured_scratch = std::fs::read_to_string(&ready_file)
        .expect("tracked script must write GOAT_SCRATCH before settle")
        .trim()
        .to_owned();
    assert!(
        !captured_scratch.is_empty(),
        "GOAT_SCRATCH must be injected into tracked project script env"
    );
    assert!(Path::new(&captured_scratch).is_dir());
    assert_eq!(
        host.inner.forge.project_scripts().running_scripts().len(),
        1
    );
    assert!(host.inner.forge.project_scripts().running_scripts()[0].stop_on_settle);

    // Settling the thread through Host::organize terminates and reaps the tracked script.
    host.organize(
        &tid,
        crate::thread_actions::OrganizeOp::Settle {
            settled_at: None,
            expected_latest_run_id: None,
        },
    )
    .await
    .unwrap();

    let stop_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < stop_deadline {
        if handle.is_reaped()
            && host
                .inner
                .forge
                .project_scripts()
                .running_scripts()
                .is_empty()
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(
        handle.is_reaped(),
        "production-spawned stop_on_settle script must be terminated and reaped on settle"
    );
    assert!(
        host.inner
            .forge
            .project_scripts()
            .running_scripts()
            .is_empty()
    );

    host.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn deleting_thread_stops_tracked_script_and_releases_held_worktree_lease() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let repo_dir = tmp.path().join("repo");
    let wt_dir = tmp.path().join("wt-del-lease");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&repo_dir).unwrap();
    std::fs::create_dir_all(&wt_dir).unwrap();

    let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
    let opts =
        crate::core::HostOptions::new(data.clone(), 1, "t".into(), repo_dir.display().to_string());
    let host = crate::core::Host::open(
        opts,
        std::sync::Arc::new(store),
        std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let tid = goat2_contracts::ThreadId::new("thr-del-lease");
    host.create(
        &tid,
        goat2_contracts::ThreadCreated {
            capability_ceiling: None,
            kind: goat2_contracts::ThreadKind::User,
            title: "Del Lease".into(),
            project_id: None,
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: Some(goat2_contracts::ThreadWorkspace {
                mode: goat2_contracts::ThreadEnvMode::Worktree,
                root: repo_dir.display().to_string(),
                worktree_path: Some(wt_dir.display().to_string()),
                branch: Some("feat/del-lease".into()),
                base_ref: Some("main".into()),
                managed: true,
                preparation: None,
                note: None,
                repository: None,
                same_repository: None,
            }),
            client_request_id: None,
            request_hash: None,
            engine: goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: goat2_contracts::ModelSelection {
                    instance_id: "codex".into(),
                    model: "m".into(),
                    options: None,
                },
                runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                cwd: wt_dir.display().to_string(),
            },
            follow_up_mode: goat2_contracts::FollowUpMode::Steer,
            bot_work_kind: None,
            google_workspace_connectors: None,
        },
    )
    .unwrap();

    let ready = tmp.path().join("del-lease.ready");
    let hold = crate::worktree::lease::try_share(&wt_dir).unwrap();
    let handle = host
        .inner
        .forge
        .project_scripts()
        .spawn_tracked_script(
            host.inner.forge.project_scripts().script_epochs(&tid),
            tid.clone(),
            wt_dir.display().to_string(),
            "dev-server",
            Path::new("/bin/sh"),
            &format!("echo ready > '{}'; exec sleep 60", ready.display()),
            &repo_dir,
            true,
        )
        .await
        .unwrap();
    let waiter_handle = handle.clone();
    let waiter = tokio::spawn(async move {
        let _hold = hold;
        let _ = waiter_handle.wait_exit().await;
    });

    // Wait for the fake child to prove it started before deleting the thread.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline && !ready.exists() {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(ready.exists(), "tracked child did not start");
    assert!(
        crate::worktree::lease::try_lease(&wt_dir).is_none(),
        "exclusive lease must be blocked while waiter holds shared lease"
    );

    // Deleting the thread must stop & reap the tracked script so the waiter exits and releases `_hold`.
    host.delete_thread(&tid).await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), waiter)
        .await
        .expect("waiter must exit promptly after thread delete")
        .unwrap();
    assert!(handle.is_reaped());
    assert!(
        crate::worktree::lease::try_lease(&wt_dir).is_some(),
        "exclusive worktree lease must be acquirable after deleting the thread"
    );

    host.shutdown().await;
}

/// P1:281 + P0-01.4 (GOAT 1 #3236): the host fills a project's repository identity from the
/// configured remote (never an insteadOf rewrite), and no URL in it keeps a credential.
#[tokio::test]
async fn host_fills_repository_identity_from_the_configured_remote_without_credentials() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = |name: &str, remote: Option<&str>| {
        let dir = tmp.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        git_cmd(&dir, &["init", "-q"]);
        if let Some(url) = remote {
            git_cmd(&dir, &["remote", "add", "origin", url]);
        }
        dir
    };
    // An insteadOf rule that would put a token into every github.com URL git prints.
    let github = repo("Repo", Some("https://github.com/Owner/Repo.git"));
    git_cmd(
        &github,
        &[
            "config",
            "url.https://x-access-token:SEKRET123@github.com/.insteadOf",
            "https://github.com/",
        ],
    );
    assert!(
        git_cmd(&github, &["remote", "-v"]).contains("SEKRET123"),
        "fixture: git prints the rewritten URL"
    );
    // A configured URL that carries credentials itself, and an ssh remote with a login name.
    let gitlab = repo(
        "proj",
        Some("https://alice:tok999@gitlab.com/Group/Proj.git?private_token=q1#frag"),
    );
    let ssh = repo("ssh-repo", Some("git@github.com:Owner/Other.git"));
    // No identity: a plain folder, and a repository whose only remote is a local path.
    let plain = tmp.path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let local = repo("local", Some("../elsewhere"));

    let data = tmp.path().join("data");
    let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
    let opts =
        crate::core::HostOptions::new(data.clone(), 1, "t".into(), github.display().to_string());
    let host = crate::core::Host::open(
        opts,
        std::sync::Arc::new(store),
        std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    let projects = host.inner.forge.projects().as_ref().unwrap().clone();
    for (id, root) in [
        ("p-github", &github),
        ("p-gitlab", &gitlab),
        ("p-ssh", &ssh),
        ("p-plain", &plain),
        ("p-local", &local),
    ] {
        projects.create(create(id, root)).unwrap();
    }
    host.start(&[]).await.unwrap();

    let identity = |id: &str| {
        projects
            .get(&pid(id), false)
            .and_then(|p| p.repository_identity)
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while ["p-github", "p-gitlab", "p-ssh"]
        .iter()
        .any(|id| identity(id).is_none())
        && std::time::Instant::now() < deadline
    {
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }

    let gh = identity("p-github").expect("github identity filled");
    assert_eq!(gh.canonical_key.as_str(), "github.com/owner/repo");
    assert_eq!(gh.locator.source.as_str(), "git-remote");
    assert_eq!(gh.locator.remote_name.as_str(), "origin");
    assert_eq!(
        gh.locator.remote_url.as_str(),
        "https://github.com/Owner/Repo.git"
    );
    assert_eq!(gh.provider.as_ref().map(|p| p.as_str()), Some("github"));
    assert_eq!(
        gh.display_name.as_ref().map(|p| p.as_str()),
        Some("Owner/Repo")
    );
    assert_eq!(gh.owner.as_ref().map(|p| p.as_str()), Some("Owner"));
    assert_eq!(gh.name.as_ref().map(|p| p.as_str()), Some("Repo"));
    assert_eq!(
        gh.root_path.as_ref().map(|p| p.as_str().to_owned()),
        Some(git_cmd(&github, &["rev-parse", "--show-toplevel"]))
    );

    let gl = identity("p-gitlab").expect("gitlab identity filled");
    assert_eq!(gl.canonical_key.as_str(), "gitlab.com/group/proj");
    assert_eq!(
        gl.locator.remote_url.as_str(),
        "https://gitlab.com/Group/Proj.git"
    );
    assert_eq!(gl.provider.as_ref().map(|p| p.as_str()), Some("gitlab"));

    let sh = identity("p-ssh").expect("ssh identity filled");
    assert_eq!(sh.canonical_key.as_str(), "github.com/owner/other");
    assert_eq!(sh.locator.remote_url.as_str(), "github.com:Owner/Other.git");

    assert!(identity("p-plain").is_none());
    assert!(identity("p-local").is_none());

    let every_project = serde_json::to_string(&projects.list(true)).unwrap();
    for secret in [
        "SEKRET123",
        "x-access-token",
        "alice",
        "tok999",
        "q1",
        "frag",
    ] {
        assert!(
            !every_project.contains(secret),
            "{secret} reached the project rows"
        );
    }
    let on_disk = std::fs::read_to_string(data.join(PROJECTS_FILE_NAME)).unwrap();
    assert!(
        on_disk.contains("github.com/owner/repo"),
        "identity is kept"
    );
    for secret in ["SEKRET123", "x-access-token", "alice", "tok999"] {
        assert!(!on_disk.contains(secret), "{secret} reached projects.json");
    }

    host.shutdown().await;
}

/// P15-PR5: a project script gets its project's secrets in memory only: through its environment,
/// redacted from stored text while it runs, never in any file GOAT writes; a secret this machine
/// cannot read refuses the start by key, without the value and without starting anything.
#[cfg(unix)]
#[tokio::test]
async fn run_project_script_injects_project_secrets_in_memory_and_refuses_unready_ones() {
    use goat2_contracts::{
        EngineConfig, FollowUpMode, ModelSelection, ProjectScript, ProjectScriptIconKnown,
        ProjectSecretBinding, ProjectSecrets, RuntimeMode, ThreadCreated, ThreadEnvMode,
        ThreadKind, ThreadWorkspace,
    };

    const VALUE: &str = "p15-injected-s3cret-value";

    struct Reader;
    #[async_trait::async_trait]
    impl crate::secrets::ReferenceReader for Reader {
        async fn read(
            &self,
            _reference: &goat2_contracts::SecretReference,
        ) -> Result<crate::secrets::SecretValue, ()> {
            Err(())
        }

        async fn read_with(
            &self,
            reference: &goat2_contracts::SecretReference,
            options: &crate::secrets::ReadOptions,
        ) -> Result<crate::secrets::SecretValue, crate::secrets::ReadFailure> {
            assert_eq!(options.budget, crate::secrets::ReadBudget::ProcessStart);
            match reference.reference.as_str() {
                "op://v/i/key" => Ok(crate::secrets::SecretValue::new(VALUE)),
                _ => Err(crate::secrets::ReadFailure::cli_failed(
                    "The 1Password CLI (op)",
                    &format!("not signed in (near {VALUE})"),
                )),
            }
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let repo_dir = tmp.path().join("repo");
    let wt_dir = tmp.path().join("wt");
    let out_dir = tmp.path().join("out");
    for dir in [&repo_dir, &wt_dir, &out_dir] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let (store, _) = crate::store::LaneAStore::open(&data).unwrap();
    let mut opts =
        crate::core::HostOptions::new(data.clone(), 1, "t".into(), repo_dir.display().to_string());
    opts.project_script_shell = Some(PathBuf::from("/bin/sh"));
    opts.secret_reader = Some(std::sync::Arc::new(Reader));
    let host = crate::core::Host::open(
        opts,
        std::sync::Arc::new(store),
        std::sync::Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        crate::stall::StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let seen = out_dir.join("seen");
    let script = |id: &str, command: String| ProjectScript {
        id: ProjectText::parse(id).unwrap(),
        name: ProjectText::parse(id).unwrap(),
        command: ProjectText::parse(&command).unwrap(),
        icon: ProjectScriptIconKnown::Play.into(),
        run_on_worktree_create: false,
        run_on_settle: None,
        stop_on_settle: Some(true),
        run_as_check: None,
        check_in_shared_checkout: None,
        run_async: None,
        preview_url: None,
        auto_open_preview: None,
    };
    let mut create_input = create("p-secret-script", &repo_dir);
    create_input.scripts = Some(vec![
        script(
            "dev",
            format!(
                "printf '%s\\n' \"$API_KEY\" > '{}'; exec sleep 60",
                seen.display()
            ),
        ),
        script(
            "broken",
            format!("touch '{}/broken-ran'", out_dir.display()),
        ),
        // The settle script (P15-PR5): it gets the project's secrets too.
        ProjectScript {
            run_on_settle: Some(true),
            stop_on_settle: None,
            ..script(
                "settle",
                format!(
                    "printf '%s\\n' \"$API_KEY\" > '{}'",
                    out_dir.join("settled").display()
                ),
            )
        },
    ]);
    let projects = host.inner.forge.projects().as_ref().unwrap().clone();
    projects.create(create_input).unwrap();
    let secrets = |env: &[(&str, &str)]| ProjectSecrets {
        env: env
            .iter()
            .map(|(key, reference)| ProjectSecretBinding {
                key: (*key).into(),
                reference: (*reference).into(),
            })
            .collect(),
        ..ProjectSecrets::default()
    };
    let mut patch = crate::projects::ProjectPatch::new(pid("p-secret-script"));
    patch.secrets = Some(Some(secrets(&[("API_KEY", "op://v/i/key")])));
    projects.update(patch).unwrap();

    let tid = ThreadId::new("thr-secret-script");
    host.create(
        &tid,
        ThreadCreated {
            capability_ceiling: None,
            kind: ThreadKind::User,
            title: "Secret Script Thread".into(),
            project_id: Some(pid("p-secret-script")),
            bot_id: None,
            parent: None,
            launched_by: None,
            side_chat_of: None,
            forked_from: None,
            engine_ref: None,
            workspace: Some(ThreadWorkspace {
                mode: ThreadEnvMode::Worktree,
                root: repo_dir.display().to_string(),
                worktree_path: Some(wt_dir.display().to_string()),
                branch: Some("feat/secret".into()),
                base_ref: Some("main".into()),
                managed: true,
                preparation: None,
                note: None,
                repository: None,
                same_repository: None,
            }),
            client_request_id: None,
            request_hash: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "m".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: wt_dir.display().to_string(),
            },
            follow_up_mode: FollowUpMode::Steer,
            bot_work_kind: None,
            google_workspace_connectors: None,
        },
    )
    .unwrap();

    host.run_project_script(&tid, "dev").await.unwrap();
    // AGENTS.md fake-child rule: wait (bounded) for the script to prove it ran.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline
        && !std::fs::read_to_string(&seen).is_ok_and(|s| s.ends_with('\n'))
    {
        // discipline-allow: test-fixed-sleep poll step of a bounded wait (10 s) for a state the child or host reports, never a fixed-sleep read
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }
    assert_eq!(
        std::fs::read_to_string(&seen).unwrap().trim(),
        VALUE,
        "the script's env had it"
    );
    assert_eq!(
        crate::secrets::redact::redact_text(&format!("log {VALUE}")),
        "log [REDACTED]",
        "redacted while the script runs"
    );
    // No file GOAT wrote (data dir, repository, worktree) holds the value.
    fn holds(dir: &Path, needle: &[u8]) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                found.extend(holds(&path, needle));
            } else if std::fs::read(&path)
                .is_ok_and(|bytes| bytes.windows(needle.len()).any(|w| w == needle))
            {
                found.push(path);
            }
        }
        found
    }
    for dir in [&data, &repo_dir, &wt_dir] {
        let found = holds(dir, VALUE.as_bytes());
        assert!(found.is_empty(), "{found:?}");
    }

    // A secret this machine cannot read refuses the start, by key and without the value.
    let mut patch = crate::projects::ProjectPatch::new(pid("p-secret-script"));
    patch.secrets = Some(Some(secrets(&[
        ("API_KEY", "op://v/i/key"),
        ("DB_URL", "op://v/i/db"),
    ])));
    projects.update(patch).unwrap();
    let Err(refused) = host.run_project_script(&tid, "broken").await else {
        panic!("a start with an unready secret is refused");
    };
    let shown = format!("{refused:?}");
    assert!(
        shown.contains("DB_URL") && !shown.contains(VALUE),
        "{shown}"
    );
    assert!(!out_dir.join("broken-ran").exists(), "nothing started");

    // Back to a secret this machine can read, so the settle script runs with it.
    let mut patch = crate::projects::ProjectPatch::new(pid("p-secret-script"));
    patch.secrets = Some(Some(secrets(&[("API_KEY", "op://v/i/key")])));
    projects.update(patch).unwrap();
    host.organize(
        &tid,
        crate::thread_actions::OrganizeOp::Settle {
            settled_at: None,
            expected_latest_run_id: None,
        },
    )
    .await
    .unwrap();
    let settled = out_dir.join("settled");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline
        && !std::fs::read_to_string(&settled).is_ok_and(|s| s.ends_with('\n'))
    {
        // discipline-allow: test-fixed-sleep poll step of a bounded wait (10 s) for a state the child or host reports, never a fixed-sleep read
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }
    assert_eq!(
        std::fs::read_to_string(&settled).unwrap().trim(),
        VALUE,
        "the settle script's env had it"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline
        && !host
            .inner
            .forge
            .project_scripts()
            .running_scripts()
            .is_empty()
    {
        // discipline-allow: test-fixed-sleep poll step of a bounded wait (10 s) for a state the child or host reports, never a fixed-sleep read
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }
    assert!(
        host.inner
            .forge
            .project_scripts()
            .running_scripts()
            .is_empty()
    );
    // The settle stop takes the script off the list, then ends it; the value stays registered until
    // the script is gone, so wait (bounded) for that.
    let logged = || crate::secrets::redact::redact_text(&format!("log {VALUE}"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline && logged() != format!("log {VALUE}") {
        // discipline-allow: test-fixed-sleep poll step of a bounded wait (10 s) for a state the child or host reports, never a fixed-sleep read
        tokio::time::sleep(std::time::Duration::from_millis(15)).await;
    }
    assert_eq!(
        logged(),
        format!("log {VALUE}"),
        "unregistered once the script is gone"
    );
    host.shutdown().await;
}
