//! A restore whose thread was checked, then deleted while the restore was still recreating the
//! worktree, must not start the thread's stop_on_settle setup script afterwards: restore reads the
//! script epochs before it checks the thread (review: restore authorization). Its own test binary,
//! because it puts a git wrapper first on PATH that pauses `git worktree add` while armed.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::storage_cleanup::WorkspaceRestoreMode;
use goat2_contracts::{
    ClientFrame, ModelSelection, ThreadCard, ThreadId, ThreadKind, ThreadStatus, WorkspaceStrategy,
    WorktreePreparation,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

fn git(cwd: &Path, args: &[&str]) {
    let out = goat2_host_testkit::git()
        .args([
            "-c",
            "user.name=GOAT Test",
            "-c",
            "user.email=test@goat.invalid",
        ])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

async fn wait_card(host: &Host, id: &ThreadId, pred: impl Fn(&ThreadCard) -> bool) -> ThreadCard {
    let since = Instant::now();
    loop {
        if let Some(card) = host.store().card(id)
            && pred(&card)
        {
            return card;
        }
        assert!(
            since.elapsed() < Duration::from_secs(15),
            "card {id} never got there"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Waits (bounded) for `path` to exist.
async fn appears(path: &Path, what: &str) {
    let since = Instant::now();
    while !path.exists() {
        assert!(
            since.elapsed() < Duration::from_secs(15),
            "{what} never happened"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn lines(path: &Path) -> usize {
    std::fs::read_to_string(path).map_or(0, |text| text.lines().count())
}

#[test]
fn a_restore_paused_after_its_checks_starts_no_setup_script_once_its_thread_is_deleted() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let real_git = std::env::split_paths(&path_var)
        .map(|d| d.join("git"))
        .find(|p| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
        .expect("git on PATH");
    let (arm, ready, go) = (root.join("arm"), root.join("ready"), root.join("go"));
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let wrapper = format!(
        "#!/bin/sh\ncase \" $* \" in *\" worktree add \"*) if [ -e '{a}' ]; then : > '{r}'; i=0; while [ ! -e '{g}' ] && [ $i -lt 3000 ]; do sleep 0.01; i=$((i+1)); done; fi;; esac\nexec '{git}' \"$@\"\n",
        a = arm.display(),
        r = ready.display(),
        g = go.display(),
        git = real_git.display()
    );
    std::fs::write(bin.join("git"), wrapper).unwrap();
    std::fs::set_permissions(bin.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut paths = vec![bin];
    paths.extend(std::env::split_paths(&path_var));
    // SAFETY: set before the runtime starts any thread; this binary holds this one test only.
    unsafe { std::env::set_var("PATH", std::env::join_paths(paths).unwrap()) };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let _ = goat2_host::worktree::handles::TEST_RUNNER.set(|| {
            goat2_host::worktree::handles::OpenHandles {
                complete: true,
                holders: Vec::new(),
            }
        });
        let (store, report) = LaneAStore::open(&data).unwrap();
        let settled: Vec<ThreadId> = report
            .settled
            .iter()
            .map(|s| ThreadId::new(s.thread_id.clone()))
            .collect();
        let opts = HostOptions {
            idle_stop: Duration::from_secs(30),
            ..HostOptions::new(data.clone(), 1, "ui-token".into(), "/tmp".into())
                .with_worktree_runtime(std::sync::Arc::new(
                    goat2_host::worktree::WorktreeRuntimeDispatch,
                ))
        };
        let fake = FakeEngine::new(FakeScript::default());
        let stall = StallRecorder::open(&data).unwrap();
        let host = Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&settled).await.unwrap();

        let (origin, repo) = (root.join("origin.git"), root.join("repo"));
        std::fs::create_dir_all(&origin).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        git(&origin, &["init", "--bare", "-q", "-b", "main"]);
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "hello\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-q", "-m", "initial"]);
        git(
            &repo,
            &["remote", "add", "origin", &origin.to_string_lossy()],
        );
        git(&repo, &["push", "-q", "-u", "origin", "main"]);

        // The setup script counts its runs; async and stop_on_settle, so a restore starts it tracked.
        let marker = root.join("setup-runs");
        let scripts = serde_json::from_value(serde_json::json!([{
            "id": "prepare",
            "name": "Prepare",
            "command": format!("echo run >> '{}'", marker.display()),
            "icon": "configure",
            "runOnWorktreeCreate": true,
            "async": true,
            "stopOnSettle": true,
        }]))
        .unwrap();
        let reply = host
            .command(ClientFrame::CreateProject {
                req_id: "proj-1".into(),
                client_request_id: "proj-1".into(),
                title: goat2_contracts::ProjectText::parse("repo").unwrap(),
                workspace_root: Some(
                    goat2_contracts::ProjectText::parse(&repo.to_string_lossy()).unwrap(),
                ),
                create_workspace_root_if_missing: None,
                default_model_selection: None,
                scripts: Some(scripts),
                machine: None,
            })
            .await
            .unwrap();
        let project_id = reply.project_created.unwrap().project.id;
        let strategy: WorkspaceStrategy = serde_json::from_value(serde_json::json!({
            "type": "worktree", "baseRef": "main", "branch": "feat/race", "startFromOrigin": false,
        }))
        .unwrap();
        let reply = host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                req_id: "start-1".into(),
                client_request_id: "start-1".into(),
                kind: ThreadKind::User,
                title: Some("race".into()),
                cwd: Some(repo.to_string_lossy().into_owned()),
                project_id: Some(project_id),
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "test-model".into(),
                    options: None,
                }),
                runtime_mode: Some(goat2_contracts::RuntimeMode::FullAccess),
                mode: None,
                workspace_strategy: Some(strategy),
                text: Some("hello".into()),
                attachments: None,
                bot_id: None,
                parent: None,
                side_chat_of: None,
                machine: None,
            })
            .await
            .unwrap();
        let thread_id = reply.thread_id.unwrap();
        let card = wait_card(&host, &thread_id, |c| {
            c.workspace
                .as_ref()
                .is_some_and(|w| w.preparation == Some(WorktreePreparation::Ready))
                && c.active_run_id.is_none()
                && c.latest_run_completed_at.is_some()
        })
        .await;
        let worktree = PathBuf::from(card.workspace.unwrap().worktree_path.unwrap());
        appears(&marker, "the setup script's run at creation").await;
        // The card can become idle before the actor releases its run and the async setup
        // process releases its shared worktree lease. Restore checks both separately.
        wait_card(&host, &thread_id, |card| {
            let mut idle = false;
            host.runtime_update(&thread_id, |rt| {
                idle = !rt.busy
                    && rt.active_run.is_none()
                    && rt.start_gate.is_none()
                    && rt.live_subagents == 0;
            });
            card.status == ThreadStatus::Idle
                && idle
                && goat2_host::worktree::lease::try_lease(&worktree).is_some()
        })
        .await;
        let runs = lines(&marker);

        // The worktree is gone, so a restore recreates it with `git worktree add`, which pauses.
        std::fs::remove_dir_all(&worktree).unwrap();
        git(&repo, &["worktree", "prune"]);
        std::fs::write(&arm, "").unwrap();
        let mut restore = tokio::spawn({
            let (host, thread_id) = (host.clone(), thread_id.clone());
            async move {
                host.command(ClientFrame::RestoreThreadWorkspace {
                    machine: None,
                    req_id: "restore-1".into(),
                    client_request_id: "restore-1".into(),
                    thread_id,
                    mode: WorkspaceRestoreMode::Restore,
                })
                .await
            }
        });
        tokio::select! {
            () = appears(&ready, "the restore reaching git worktree add") => {}
            result = &mut restore => panic!("restore finished before git worktree add: {result:?}"),
        }

        // The thread is deleted to completion (its scripts stopped and forgotten) while it waits.
        let deleted = tokio::time::timeout(
            Duration::from_secs(20),
            host.command(ClientFrame::DeleteThread {
                req_id: "delete-1".into(),
                client_request_id: "delete-1".into(),
                thread_id: thread_id.clone(),
                machine: None,
            }),
        )
        .await
        .expect("the delete waited for the paused restore");
        assert!(deleted.is_ok(), "{deleted:?}");
        std::fs::write(&go, "").unwrap();
        // The restore reports the epoch guard's refusal as a failed setup start.
        let restored = restore
            .await
            .unwrap()
            .expect("the restore failed")
            .thread_workspace_restore
            .expect("no restore result");
        assert_eq!(
            restored.setup_script,
            goat2_contracts::storage_cleanup::WorkspaceSetupScript::Failed
        );

        // A started setup script appends within milliseconds; give it a bounded chance to.
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(3) {
            assert_eq!(
                lines(&marker),
                runs,
                "the setup script ran for a deleted thread"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
}
