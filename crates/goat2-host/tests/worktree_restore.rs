//! Deterministic integration tests for Part 5 S7c / P5-W Slice A4:
//! `Command::GetThreadWorkspaceStatus` and `Command::RestoreThreadWorkspace`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::storage_cleanup::{
    StorageCleanupSettingsPatch, ThreadWorkspaceState, WorkspaceRestoreMode, WorkspaceRestoredFrom,
    WorkspaceSetupScript, WorkspaceStartedFrom,
};
use goat2_contracts::{
    AgentSurfaceErrorCode, ClientFrame, LogEvent, ModelSelection, RunId, RunStarted, ThreadCard,
    ThreadId, ThreadKind, WorkspaceStrategy, WorktreePreparation,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

fn quiet_lsof() -> goat2_host::worktree::handles::OpenHandles {
    goat2_host::worktree::handles::OpenHandles {
        complete: true,
        holders: Vec::new(),
    }
}

struct TestHost {
    host: Host,
    fake: FakeEngine,
    data: PathBuf,
}

async fn open_host(data: &Path) -> TestHost {
    open_host_with(data, FakeScript::default()).await
}

async fn open_host_with(data: &Path, script: FakeScript) -> TestHost {
    let _ = goat2_host::worktree::handles::TEST_RUNNER.set(quiet_lsof);
    let (store, report) = LaneAStore::open(data).unwrap();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let fake = FakeEngine::new(script);
    let stall = StallRecorder::open(data).unwrap();
    let opts = HostOptions {
        idle_stop: Duration::from_secs(30),
        ..HostOptions::new(data.to_path_buf(), 1, "ui-token".into(), "/tmp".into())
            .with_worktree_runtime(std::sync::Arc::new(
                goat2_host::worktree::WorktreeRuntimeDispatch,
            ))
    };
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();
    TestHost {
        host,
        fake,
        data: data.to_path_buf(),
    }
}

fn git(cwd: &Path, args: &[&str]) -> String {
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
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} in {}: {}",
        cwd.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn make_repo_with_origin(root: &Path) -> (PathBuf, PathBuf) {
    let origin = root.join("origin.git");
    std::fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--bare", "-q", "-b", "main"]);

    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README.md"), "hello\n").unwrap();
    std::fs::write(repo.join("keep.txt"), "keep\n").unwrap();
    std::fs::write(repo.join("drop.txt"), "drop me\n").unwrap();
    std::fs::write(repo.join(".gitignore"), "ignored.local\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "initial"]);
    git(
        &repo,
        &["remote", "add", "origin", &origin.to_string_lossy()],
    );
    git(&repo, &["push", "-q", "-u", "origin", "main"]);
    git(&repo, &["remote", "set-head", "origin", "main"]);
    (repo, origin)
}

async fn register_project(host: &Host, repo: &Path) -> goat2_contracts::ProjectId {
    let reply = host
        .command(ClientFrame::CreateProject {
            req_id: "proj-1".into(),
            client_request_id: format!("proj-{}", uuid::Uuid::new_v4().simple()),
            title: goat2_contracts::ProjectText::parse("repo").unwrap(),
            workspace_root: Some(
                goat2_contracts::ProjectText::parse(&repo.to_string_lossy()).unwrap(),
            ),
            create_workspace_root_if_missing: None,
            default_model_selection: None,
            scripts: None,
            machine: None,
        })
        .await
        .unwrap();
    reply.project_created.unwrap().project.id
}

async fn wait_card(host: &Host, id: &ThreadId, pred: impl Fn(&ThreadCard) -> bool) -> ThreadCard {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(card) = host.store().card(id)
            && pred(&card)
        {
            return card;
        }
        assert!(Instant::now() < deadline, "timed out waiting for card {id}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn test_model() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: "test-model".into(),
        options: None,
    }
}

async fn start_worktree_thread(
    host: &Host,
    project_id: &goat2_contracts::ProjectId,
    repo: &Path,
    branch: &str,
) -> (ThreadId, PathBuf) {
    let strategy: WorkspaceStrategy = serde_json::from_value(serde_json::json!({
        "type": "worktree",
        "baseRef": "main",
        "branch": branch,
        "startFromOrigin": false,
    }))
    .unwrap();
    start_with_strategy(
        host,
        project_id,
        repo,
        &format!("Work on {branch}"),
        strategy,
    )
    .await
}

async fn start_with_strategy(
    host: &Host,
    project_id: &goat2_contracts::ProjectId,
    repo: &Path,
    title: &str,
    strategy: WorkspaceStrategy,
) -> (ThreadId, PathBuf) {
    let key = format!("start-{}", uuid::Uuid::new_v4().simple());
    let reply = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            req_id: key.clone(),
            client_request_id: key,
            kind: ThreadKind::User,
            title: Some(title.into()),
            cwd: Some(repo.to_string_lossy().into_owned()),
            project_id: Some(project_id.clone()),
            model_selection: Some(test_model()),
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
    let card = wait_card(host, &thread_id, |c| {
        c.workspace
            .as_ref()
            .is_some_and(|w| w.preparation == Some(WorktreePreparation::Ready))
            && c.active_run_id.is_none()
            && c.latest_run_completed_at.is_some()
            // The log ends the run before the host clears its busy flag, which refuses a restore.
            && !host.card_runtime_busy(c)
    })
    .await;
    let wt = PathBuf::from(card.workspace.unwrap().worktree_path.unwrap());
    (thread_id, wt)
}

async fn get_status(
    host: &Host,
    thread_id: &ThreadId,
) -> goat2_contracts::storage_cleanup::ThreadWorkspaceStatus {
    let key = format!("status-{}", uuid::Uuid::new_v4().simple());
    host.command(ClientFrame::GetThreadWorkspaceStatus {
        machine: None,
        req_id: key.clone(),
        client_request_id: key,
        thread_id: thread_id.clone(),
    })
    .await
    .unwrap()
    .thread_workspace_status
    .map(|status| *status)
    .unwrap()
}

async fn restore_cmd(
    host: &Host,
    key: &str,
    thread_id: &ThreadId,
    mode: WorkspaceRestoreMode,
) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
    host.command(ClientFrame::RestoreThreadWorkspace {
        machine: None,
        req_id: format!("req-{}", uuid::Uuid::new_v4().simple()),
        client_request_id: key.to_string(),
        thread_id: thread_id.clone(),
        mode,
    })
    .await
}

#[tokio::test]
async fn person_handoff_creates_a_managed_worktree_and_replays() {
    let dir = tempfile::tempdir().unwrap();
    let t = open_host(dir.path()).await;
    let (repo, _) = make_repo_with_origin(dir.path());
    let command = "echo setup-ok; echo ran >> .setup-runs";
    std::fs::write(
        repo.join("goat.json"),
        serde_json::json!({"scripts": [{
            "name":"Prepare", "command":command, "runOnWorktreeCreate":true, "async":false
        }]})
        .to_string(),
    )
    .unwrap();
    git(&repo, &["add", "goat.json"]);
    git(&repo, &["commit", "-qm", "configure handoff setup"]);
    git(&repo, &["push", "-q", "origin", "main"]);
    let script = goat2_host::worktree::setup_script::ProjectScriptSpec {
        id: "Prepare".into(),
        name: "Prepare".into(),
        command: command.into(),
        run_on_worktree_create: true,
        run_async: Some(false),
    };
    goat2_host::worktree::setup_script::approve_project_setup_script(
        &t.data, &repo, &repo, &script,
    )
    .unwrap();
    let project_id = register_project(&t.host, &repo).await;
    let start: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "start_thread", "reqId": "start-handoff", "clientRequestId": "start-handoff",
        "kind": "user", "title": "Handoff", "cwd": repo.to_string_lossy(),
        "projectId": project_id, "modelSelection": test_model(), "runtimeMode": "full-access"
    }))
    .unwrap();
    let id = t.host.command(start).await.unwrap().thread_id.unwrap();
    // The handoff decoder accepts a longer prompt than send_input. Refuse it
    // before touching Git so the same thread can still be handed off.
    let oversized = serde_json::from_value(serde_json::json!({
        "type": "handoff_worktree", "reqId": "long", "clientRequestId": "long",
        "threadId": id, "branch": "oversized", "continuationPrompt": "x".repeat(65537)
    }))
    .unwrap();
    assert_eq!(
        t.host.command(oversized).await.unwrap_err().reason,
        "payload_too_large"
    );
    assert!(git(&repo, &["branch", "--list", "oversized"]).is_empty());
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "handoff_worktree", "reqId": "handoff", "clientRequestId": "handoff",
        "threadId": id, "branch": "feature/handoff", "baseRef": "main", "startFromOrigin": true,
        "continuationPrompt": "continue in the worktree"
    }))
    .unwrap();
    let first = t
        .host
        .command(frame.clone())
        .await
        .unwrap()
        .worktree_handoff
        .unwrap();
    let second = t
        .host
        .command(frame.clone())
        .await
        .unwrap()
        .worktree_handoff
        .unwrap();
    assert_eq!(first, second);
    let path = PathBuf::from(first.worktree_path.as_str());
    assert!(first.started_from_origin);
    assert_eq!(
        std::fs::read_to_string(path.join(".setup-runs")).unwrap(),
        "ran\n"
    );
    let setup = serde_json::to_value(&first.setup_script).unwrap();
    assert_eq!(setup["status"], "completed");
    assert_eq!(setup["exitCode"], 0);
    assert!(setup["outputTail"].as_str().unwrap().contains("setup-ok"));
    assert!(path.is_dir());
    assert_eq!(git(&path, &["branch", "--show-current"]), "feature/handoff");
    let records = goat2_host::worktree::managed_record::load(dir.path()).unwrap();
    assert!(
        records
            .iter()
            .any(|record| goat2_host::worktree::managed_record::owns(record, &path))
    );
    t.host.shutdown().await;
    drop(t);
    let reopened = open_host(dir.path()).await;
    let replay = reopened
        .host
        .command(frame)
        .await
        .unwrap()
        .worktree_handoff
        .unwrap();
    assert_eq!(first, replay);
    assert_eq!(
        std::fs::read_to_string(path.join(".setup-runs")).unwrap(),
        "ran\n"
    );
    assert_eq!(reopened.host.store().read_after(&id, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.text == "continue in the worktree")).count(), 1);
    reopened.host.shutdown().await;
}

async fn person_handoff_recovers_after_interruption(point: &str) {
    let dir = tempfile::tempdir().unwrap();
    let t = open_host(dir.path()).await;
    let (repo, _) = make_repo_with_origin(dir.path());
    let command = "echo ran >> .setup-runs";
    std::fs::write(
        repo.join("goat.json"),
        serde_json::json!({"scripts": [{
            "name": "Prepare", "command": command, "runOnWorktreeCreate": true, "async": false
        }]})
        .to_string(),
    )
    .unwrap();
    git(&repo, &["add", "goat.json"]);
    git(&repo, &["commit", "-qm", "configure handoff setup"]);
    git(&repo, &["push", "-q", "origin", "main"]);
    let script = goat2_host::worktree::setup_script::ProjectScriptSpec {
        id: "Prepare".into(),
        name: "Prepare".into(),
        command: command.into(),
        run_on_worktree_create: true,
        run_async: Some(false),
    };
    goat2_host::worktree::setup_script::approve_project_setup_script(
        &t.data, &repo, &repo, &script,
    )
    .unwrap();
    let project_id = register_project(&t.host, &repo).await;
    let start: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "start_thread", "reqId": "start-recovery", "clientRequestId": "start-recovery",
        "kind": "user", "title": "Recovery", "cwd": repo.to_string_lossy(),
        "projectId": project_id, "modelSelection": test_model(), "runtimeMode": "full-access"
    }))
    .unwrap();
    let id = t.host.command(start).await.unwrap().thread_id.unwrap();
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "handoff_worktree", "reqId": "recover", "clientRequestId": "recover",
        "threadId": id, "branch": "feature/recovery", "baseRef": "main", "startFromOrigin": true,
        "continuationPrompt": "continue exactly once"
    }))
    .unwrap();
    goat2_host::worktree::handoff_person::test_hooks::interrupt_once(&t.data, point);
    let interrupted = t.host.command(frame.clone()).await.unwrap_err();
    assert_eq!(interrupted.reason, "unknown_outcome");
    let before = t.host.store().read_after(&id, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.text == "continue exactly once")).count();
    assert_eq!(before, usize::from(point == "after_send"));
    let workspace = t.host.store().card(&id).unwrap().workspace.unwrap();
    assert!(workspace.managed);
    let path = PathBuf::from(workspace.worktree_path.unwrap());
    t.host.shutdown().await;
    drop(t);

    let reopened = open_host(dir.path()).await;
    let result = reopened
        .host
        .command(frame.clone())
        .await
        .unwrap()
        .worktree_handoff
        .unwrap();
    if point == "after_setup" {
        let setup = serde_json::to_value(&result.setup_script).unwrap();
        assert_eq!(setup["status"], "failed", "{setup}");
    }
    assert_eq!(result.worktree_path.as_str(), path.to_string_lossy());
    let replay = reopened
        .host
        .command(frame)
        .await
        .unwrap()
        .worktree_handoff
        .unwrap();
    assert_eq!(result, replay);
    let changed: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "handoff_worktree", "reqId": "recover-changed", "clientRequestId": "recover",
        "threadId": id, "branch": "feature/recovery", "baseRef": "main", "startFromOrigin": true,
        "continuationPrompt": "different continuation"
    }))
    .unwrap();
    assert_eq!(
        reopened.host.command(changed).await.unwrap_err().reason,
        "idempotency_conflict"
    );
    let inputs = reopened.host.store().read_after(&id, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.text == "continue exactly once")).count();
    assert_eq!(inputs, 1);
    let records = goat2_host::worktree::managed_record::load(dir.path()).unwrap();
    assert_eq!(
        records
            .iter()
            .filter(|record| goat2_host::worktree::managed_record::owns(record, &path))
            .count(),
        1
    );
    assert_eq!(
        std::fs::read_to_string(path.join(".setup-runs")).unwrap(),
        "ran\n"
    );
    assert_eq!(
        reopened
            .host
            .store()
            .card(&id)
            .unwrap()
            .workspace
            .unwrap()
            .worktree_path
            .as_deref(),
        Some(path.to_str().unwrap())
    );
    reopened.host.shutdown().await;
}

#[tokio::test]
async fn person_handoff_recovers_after_bind_before_send() {
    person_handoff_recovers_after_interruption("after_bind").await;
}

#[tokio::test]
async fn person_handoff_does_not_repeat_setup_with_an_uncertain_outcome() {
    person_handoff_recovers_after_interruption("after_setup").await;
}

#[tokio::test]
async fn person_handoff_recovers_after_send_before_receipt() {
    person_handoff_recovers_after_interruption("after_send").await;
}

#[tokio::test]
async fn status_covers_none_present_and_missing_worktrees() {
    let dir = tempfile::tempdir().unwrap();
    let t = open_host(dir.path()).await;
    let (repo, _) = make_repo_with_origin(dir.path());
    let project_id = register_project(&t.host, &repo).await;

    // 1. Unknown thread -> state "none".
    let missing_id = ThreadId::new("thr_does_not_exist");
    let st = get_status(&t.host, &missing_id).await;
    assert_eq!(st.state, ThreadWorkspaceState::None);
    assert_eq!(st.worktree_path, None);
    assert_eq!(st.branch, None);
    assert_eq!(st.snapshot, None);
    assert_eq!(st.recreatable, None);

    // 2. Local thread (no worktree) -> state "none", restore refuses not_a_worktree_thread.
    let local_reply = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            req_id: "local".into(),
            client_request_id: "local".into(),
            kind: ThreadKind::User,
            title: Some("Local".into()),
            cwd: Some(repo.to_string_lossy().into_owned()),
            project_id: Some(project_id.clone()),
            model_selection: Some(test_model()),
            runtime_mode: Some(goat2_contracts::RuntimeMode::FullAccess),
            mode: None,
            workspace_strategy: None,
            text: None,
            attachments: None,
            bot_id: None,
            parent: None,
            side_chat_of: None,
            machine: None,
        })
        .await
        .unwrap();
    let local_id = local_reply.thread_id.unwrap();
    assert_eq!(
        get_status(&t.host, &local_id).await.state,
        ThreadWorkspaceState::None
    );
    let err = restore_cmd(
        &t.host,
        "restore-local",
        &local_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, AgentSurfaceErrorCode::FailedPrecondition);
    assert_eq!(err.reason, "not_a_worktree_thread");

    // 3. Worktree thread present -> state "present"; restore returns restoredFrom="present".
    let (wt_id, wt_path) = start_worktree_thread(&t.host, &project_id, &repo, "feat/present").await;
    let st = get_status(&t.host, &wt_id).await;
    assert_eq!(st.state, ThreadWorkspaceState::Present);
    assert_eq!(
        st.worktree_path.as_ref().map(|p| p.0.as_str()),
        Some(wt_path.to_string_lossy().as_ref())
    );
    assert_eq!(
        st.branch.as_ref().map(|b| b.0.as_str()),
        Some("feat/present")
    );
    assert_eq!(st.snapshot, None);
    assert_eq!(st.setup_incomplete, None);
    assert_eq!(st.recreatable, None);

    let present_res = restore_cmd(
        &t.host,
        "restore-present",
        &wt_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap()
    .thread_workspace_restore
    .unwrap();
    assert_eq!(present_res.restored_from, WorkspaceRestoredFrom::Present);
    assert_eq!(present_res.setup_script, WorkspaceSetupScript::None);
    assert_eq!(
        present_res.head_sha.0,
        git(&wt_path, &["rev-parse", "HEAD"])
    );

    // 4. Externally deleted worktree -> state "missing", recreatable=true.
    std::fs::remove_dir_all(&wt_path).unwrap();
    let st = get_status(&t.host, &wt_id).await;
    assert_eq!(st.state, ThreadWorkspaceState::Missing);
    assert_eq!(st.snapshot, None);
    assert_eq!(st.recreatable, Some(true));
}

#[tokio::test]
async fn cleanup_then_status_and_restore_from_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let t = open_host(dir.path()).await;
    let (repo, _) = make_repo_with_origin(dir.path());
    let project_id = register_project(&t.host, &repo).await;
    let (thread_id, wt_path) =
        start_worktree_thread(&t.host, &project_id, &repo, "feat/snap-restore").await;

    // Create staged (including Next.js-style bracketed pathspec `[id]`), unstaged, untracked,
    // deleted, and ignored files.
    std::fs::write(wt_path.join("README.md"), "staged edit\n").unwrap();
    std::fs::create_dir_all(wt_path.join("app/users/[id]")).unwrap();
    std::fs::write(
        wt_path.join("app/users/[id]/page.tsx"),
        "export default function Page() { return null; }\n",
    )
    .unwrap();
    git(&wt_path, &["add", "README.md", "app/users/[id]/page.tsx"]);
    std::fs::write(wt_path.join("README.md"), "unstaged edit on top\n").unwrap();
    std::fs::write(wt_path.join("keep.txt"), "modified unstaged\n").unwrap();
    std::fs::write(wt_path.join("brand_new.txt"), "untracked file\n").unwrap();
    std::fs::remove_file(wt_path.join("drop.txt")).unwrap();
    std::fs::write(wt_path.join("ignored.local"), "secret-ignored\n").unwrap();

    let expected_head = git(&wt_path, &["rev-parse", "HEAD"]);
    let expected_index_tree = git(&wt_path, &["write-tree"]);

    // Restart the host so the finished thread's warm engine session is closed (deterministic,
    // no idle-timeout sleep), allowing storage cleanup to remove the idle worktree (settled 0 days;
    // worktree_on_merge fails closed until Forge PR merge status is wired).
    t.host.shutdown().await;
    drop(t);
    let t = open_host(dir.path()).await;

    // Settle the idle thread so worktree_settled_after_days(0) removes its worktree.
    t.host
        .command(ClientFrame::SettleThread {
            machine: None,
            req_id: "settle-1".into(),
            client_request_id: "settle-1".into(),
            thread_id: thread_id.clone(),
            expected_latest_run_id: None,
        })
        .await
        .unwrap();

    // Configure cleanup to run immediately without preview and snapshot dirty worktrees.
    t.host
        .command(ClientFrame::UpdateSettings {
            req_id: "cfg".into(),
            client_request_id: "cfg".into(),
            machine: None,
            provider_order: None,
            set_model_favorites: None,
            allowed_model_providers: None,
            driver_default_accounts: None,
            provider_account_order: None,
            paused_accounts: None,
            automatic_account_switching: None,
            exclude_api_keys_from_auto_switch: None,
            codex_allow_extra_credits: None,
            running_session_switch_policy: None,
            claude_oauth_usage_checks: None,
            remote_live_access: None,
            notifications: None,
            goat_bot_alerts: None,
            proactive_bot: None,
            new_worktrees_start_from_origin: None,
            text_generation_model_selection: None,
            source_control_writing_style: None,
            source_control_custom_instructions: None,
            follow_change_request_templates: None,
            thread_title_instructions: None,
            disabled_global_skills: None,
            agent_tool_listing: None,
            enable_agent_theme_writes: None,
            mcp_lazy_start_servers: None,
            mcp_eager_servers: None,
            disabled_built_in_skills: None,
            github_account_choices: None,
            github_account_choice_patch: None,
            pull_request_watch_policy: None,
            storage_cleanup: Some(StorageCleanupSettingsPatch {
                worktree_cleanup_preview: Some(false),
                worktree_keep_recent: Some(None),
                worktree_after_days: Some(None),
                worktree_settled_after_days: Some(Some(0)),
                worktree_on_merge: Some(false),
                worktree_snapshot_changes: Some(true),
                ..Default::default()
            }),
            worktree_cleanup: None,
            snooze_presets: None,
            snooze_limited_threads: None,
            auto_resume_limited_threads: None,
            sidebar_auto_settle_on_merge: None,
            sidebar_auto_settle_keep_pull_requests: None,
            keep_awake_while_agents_work: None,
            keep_awake_display: None,
            artifact_storage_limit_gib: None,
            project_server_idle_minutes: None,
            project_server_max_per_project: None,
            project_server_max_global: None,
            project_server_memory_cap_mib: None,
            hub_standby_replication: None,
            hub_standby_machines: None,
            lan_connections: None,
            public_webhook_base_url: None,
            direct_mode: None,
            automatic_runtime_updates: None,
            automatic_server_updates: None,
            automatic_update_window: None,
            computer_use_enabled: None,
            cua_strict_input_guards: None,
            enable_computer_screen_capture: None,
            final_confirm: None,
            vault_fence_enabled: None,
            enforce_workspace_transfer_in_full_access: None,
            default_execution_machine: None,
            prompt_suggestions: None,
            enable_agent_browser_access: None,
            blocked_browser_hosts: None,
            browser_capture_redaction: None,
            show_agent_cursor: None,
            cursor_name_label: None,
            cursor_window_border: None,
            memory_enabled: None,
            memory_sync_enabled: None,
            memory_episodic_retention: None,
            memory_dream_enabled: None,
            memory_dream_require_l1_approval: None,
            memory_dream_model: None,
            memory_dream_authorized_providers: None,
            memory_semantic_enabled: None,
            automatic_git_fetch_interval: None,
        })
        .await
        .unwrap();

    // Run storage cleanup -> removes the idle worktree after saving its 30-day snapshot.
    let cleanup = t
        .host
        .command(ClientFrame::RunStorageCleanup {
            req_id: "clean-1".into(),
            client_request_id: "clean-1".into(),
            background: false,
            machine: None,
        })
        .await
        .unwrap()
        .storage_cleanup_report
        .unwrap();
    assert_eq!(cleanup.counts.removed, 1, "{cleanup:?}");
    assert!(!wt_path.exists());

    // GetThreadWorkspaceStatus -> state "cleaned" with the verified snapshot.
    let st = get_status(&t.host, &thread_id).await;
    assert_eq!(st.state, ThreadWorkspaceState::Cleaned);
    assert_eq!(st.recreatable, Some(true));
    let snap = st.snapshot.as_ref().expect("snapshot present");
    assert_eq!(snap.thread_id, thread_id);
    assert_eq!(snap.head_sha.0, expected_head);
    assert!(snap.snapshot_ref.0.starts_with("refs/goat/snapshots/"));

    // RestoreThreadWorkspace(mode: Restore) -> restores every tracked/staged/untracked/deleted file.
    let restored = restore_cmd(
        &t.host,
        "restore-snap-1",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap()
    .thread_workspace_restore
    .unwrap();
    assert_eq!(restored.restored_from, WorkspaceRestoredFrom::Snapshot);
    assert_eq!(restored.head_sha.0, expected_head);
    assert_eq!(restored.branch.0, "feat/snap-restore");
    assert_eq!(restored.setup_script, WorkspaceSetupScript::None);
    assert_eq!(restored.started_from, None);

    assert_eq!(
        std::fs::read_to_string(wt_path.join("README.md")).unwrap(),
        "unstaged edit on top\n"
    );
    assert_eq!(
        std::fs::read_to_string(wt_path.join("keep.txt")).unwrap(),
        "modified unstaged\n"
    );
    assert_eq!(
        std::fs::read_to_string(wt_path.join("brand_new.txt")).unwrap(),
        "untracked file\n"
    );
    assert_eq!(
        std::fs::read_to_string(wt_path.join("app/users/[id]/page.tsx")).unwrap(),
        "export default function Page() { return null; }\n"
    );
    assert!(
        !wt_path.join("drop.txt").exists(),
        "deleted file stayed deleted"
    );
    assert!(
        !wt_path.join("ignored.local").exists(),
        "ignored files are never captured in snapshots"
    );
    assert_eq!(git(&wt_path, &["write-tree"]), expected_index_tree);

    // Status is now present again, and snapshot ledger row has restoredAt set.
    let after = get_status(&t.host, &thread_id).await;
    assert_eq!(after.state, ThreadWorkspaceState::Present);
    assert_eq!(after.snapshot, None);
    let inv = t
        .host
        .command(ClientFrame::ListWorktrees {
            req_id: "inv".into(),
            client_request_id: "inv".into(),
            repo: None,
        })
        .await
        .unwrap()
        .worktree_inventory
        .unwrap();
    assert!(
        inv.snapshots
            .iter()
            .any(|row| row.snapshot.snapshot_ref == snap.snapshot_ref && row.restored_at.is_some()),
        "expected snapshot row marked restored: {:?}",
        inv.snapshots
    );
}

#[tokio::test]
async fn restore_from_branch_remote_branch_base_and_interrupted_trash() {
    let dir = tempfile::tempdir().unwrap();
    let t = open_host(dir.path()).await;
    let (repo, _) = make_repo_with_origin(dir.path());
    let project_id = register_project(&t.host, &repo).await;
    let (thread_id, wt_path) =
        start_worktree_thread(&t.host, &project_id, &repo, "feat/branch-tiers").await;

    // Make a commit on the branch and push it to origin.
    std::fs::write(wt_path.join("feature.txt"), "branch commit\n").unwrap();
    git(&wt_path, &["add", "feature.txt"]);
    git(&wt_path, &["commit", "-q", "-m", "branch work"]);
    let branch_sha = git(&wt_path, &["rev-parse", "HEAD"]);
    git(&wt_path, &["push", "-q", "origin", "feat/branch-tiers"]);

    // Tier 1: Interrupted rename-to-trash (admin dir still points to wt_path/.git).
    let trash_dir = t.data.join("trash").join("worktrees");
    std::fs::create_dir_all(&trash_dir).unwrap();
    let wt_name = wt_path.file_name().unwrap().to_string_lossy().into_owned();
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    let trashed = trash_dir.join(format!("{wt_name}-{stamp}-a1b2c3d4"));
    std::fs::rename(&wt_path, &trashed).unwrap();
    std::fs::write(trashed.join("post_move.txt"), "saved in trash\n").unwrap();
    let from_trash = restore_cmd(
        &t.host,
        "restore-trash",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap()
    .thread_workspace_restore
    .unwrap();
    assert_eq!(from_trash.restored_from, WorkspaceRestoredFrom::Branch);
    assert_eq!(
        std::fs::read_to_string(wt_path.join("post_move.txt")).unwrap(),
        "saved in trash\n"
    );
    assert!(!trashed.exists());

    // Tier 2: External deletion with local branch still present -> restoredFrom "branch".
    std::fs::remove_dir_all(&wt_path).unwrap();
    let from_branch = restore_cmd(
        &t.host,
        "restore-branch",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap()
    .thread_workspace_restore
    .unwrap();
    assert_eq!(from_branch.restored_from, WorkspaceRestoredFrom::Branch);
    assert_eq!(from_branch.head_sha.0, branch_sha);
    assert_eq!(
        std::fs::read_to_string(wt_path.join("feature.txt")).unwrap(),
        "branch commit\n"
    );

    // Tier 3: Delete worktree AND local branch -> restoredFrom "remote-branch".
    std::fs::remove_dir_all(&wt_path).unwrap();
    git(&repo, &["worktree", "prune"]);
    git(&repo, &["branch", "-D", "feat/branch-tiers"]);
    let from_remote = restore_cmd(
        &t.host,
        "restore-remote",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap()
    .thread_workspace_restore
    .unwrap();
    assert_eq!(
        from_remote.restored_from,
        WorkspaceRestoredFrom::RemoteBranch
    );
    assert_eq!(from_remote.head_sha.0, branch_sha);

    // Tier 4: Delete worktree, local branch, AND remote tracking ref -> restoredFrom "base".
    std::fs::remove_dir_all(&wt_path).unwrap();
    git(&repo, &["worktree", "prune"]);
    git(&repo, &["branch", "-D", "feat/branch-tiers"]);
    git(
        &repo,
        &["update-ref", "-d", "refs/remotes/origin/feat/branch-tiers"],
    );
    let main_sha = git(&repo, &["rev-parse", "refs/heads/main"]);
    let from_base = restore_cmd(
        &t.host,
        "restore-base",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap()
    .thread_workspace_restore
    .unwrap();
    assert_eq!(from_base.restored_from, WorkspaceRestoredFrom::Base);
    assert_eq!(from_base.head_sha.0, main_sha);
    assert!(!wt_path.join("feature.txt").exists());
}

#[tokio::test]
async fn snapshot_conflict_and_passing_retry_and_fresh_mode_idempotency() {
    let dir = tempfile::tempdir().unwrap();
    let t = open_host(dir.path()).await;
    let (repo, _) = make_repo_with_origin(dir.path());
    let project_id = register_project(&t.host, &repo).await;
    let (thread_id, wt_path) =
        start_worktree_thread(&t.host, &project_id, &repo, "feat/conflict").await;

    std::fs::write(wt_path.join("README.md"), "dirty before cleanup\n").unwrap();
    let old_head = git(&wt_path, &["rev-parse", "HEAD"]);

    // Restart host so the idle engine session is closed deterministically before cleanup.
    t.host.shutdown().await;
    drop(t);
    let t = open_host(dir.path()).await;

    // Settle the idle thread so worktree_settled_after_days(0) removes its worktree.
    t.host
        .command(ClientFrame::SettleThread {
            machine: None,
            req_id: "settle-2".into(),
            client_request_id: "settle-2".into(),
            thread_id: thread_id.clone(),
            expected_latest_run_id: None,
        })
        .await
        .unwrap();

    t.host
        .command(ClientFrame::UpdateSettings {
            req_id: "cfg2".into(),
            client_request_id: "cfg2".into(),
            machine: None,
            provider_order: None,
            set_model_favorites: None,
            allowed_model_providers: None,
            driver_default_accounts: None,
            provider_account_order: None,
            paused_accounts: None,
            automatic_account_switching: None,
            exclude_api_keys_from_auto_switch: None,
            codex_allow_extra_credits: None,
            running_session_switch_policy: None,
            claude_oauth_usage_checks: None,
            remote_live_access: None,
            notifications: None,
            goat_bot_alerts: None,
            proactive_bot: None,
            new_worktrees_start_from_origin: None,
            text_generation_model_selection: None,
            source_control_writing_style: None,
            source_control_custom_instructions: None,
            follow_change_request_templates: None,
            thread_title_instructions: None,
            disabled_global_skills: None,
            agent_tool_listing: None,
            enable_agent_theme_writes: None,
            mcp_lazy_start_servers: None,
            mcp_eager_servers: None,
            disabled_built_in_skills: None,
            github_account_choices: None,
            github_account_choice_patch: None,
            pull_request_watch_policy: None,
            storage_cleanup: Some(StorageCleanupSettingsPatch {
                worktree_cleanup_preview: Some(false),
                worktree_keep_recent: Some(None),
                worktree_after_days: Some(None),
                worktree_settled_after_days: Some(Some(0)),
                worktree_on_merge: Some(false),
                worktree_snapshot_changes: Some(true),
                ..Default::default()
            }),
            worktree_cleanup: None,
            snooze_presets: None,
            snooze_limited_threads: None,
            auto_resume_limited_threads: None,
            sidebar_auto_settle_on_merge: None,
            sidebar_auto_settle_keep_pull_requests: None,
            keep_awake_while_agents_work: None,
            keep_awake_display: None,
            artifact_storage_limit_gib: None,
            project_server_idle_minutes: None,
            project_server_max_per_project: None,
            project_server_max_global: None,
            project_server_memory_cap_mib: None,
            hub_standby_replication: None,
            hub_standby_machines: None,
            lan_connections: None,
            public_webhook_base_url: None,
            direct_mode: None,
            automatic_runtime_updates: None,
            automatic_server_updates: None,
            automatic_update_window: None,
            computer_use_enabled: None,
            cua_strict_input_guards: None,
            enable_computer_screen_capture: None,
            final_confirm: None,
            vault_fence_enabled: None,
            enforce_workspace_transfer_in_full_access: None,
            default_execution_machine: None,
            prompt_suggestions: None,
            enable_agent_browser_access: None,
            blocked_browser_hosts: None,
            browser_capture_redaction: None,
            show_agent_cursor: None,
            cursor_name_label: None,
            cursor_window_border: None,
            memory_enabled: None,
            memory_sync_enabled: None,
            memory_episodic_retention: None,
            memory_dream_enabled: None,
            memory_dream_require_l1_approval: None,
            memory_dream_model: None,
            memory_dream_authorized_providers: None,
            memory_semantic_enabled: None,
            automatic_git_fetch_interval: None,
        })
        .await
        .unwrap();
    t.host
        .command(ClientFrame::RunStorageCleanup {
            req_id: "clean-2".into(),
            client_request_id: "clean-2".into(),
            background: false,
            machine: None,
        })
        .await
        .unwrap();
    assert!(!wt_path.exists());

    // Advance the local branch so restoring the old snapshot would conflict.
    let tree = git(&repo, &["rev-parse", "HEAD^{tree}"]);
    let moved_sha = git(
        &repo,
        &["commit-tree", &tree, "-p", &old_head, "-m", "moved branch"],
    );
    git(
        &repo,
        &["update-ref", "refs/heads/feat/conflict", &moved_sha],
    );

    let err = restore_cmd(
        &t.host,
        "conflict-key",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, AgentSurfaceErrorCode::Conflict);
    assert_eq!(err.reason, "snapshot_conflict");

    // Same key with different mode conflicts immediately.
    let idemp = restore_cmd(
        &t.host,
        "conflict-key",
        &thread_id,
        WorkspaceRestoreMode::Fresh,
    )
    .await
    .unwrap_err();
    assert_eq!(idemp.reason, "idempotency_conflict");

    // Start fresh creates a new managed worktree from the moved branch and rebinds the card.
    let fresh1 = restore_cmd(
        &t.host,
        "fresh-key",
        &thread_id,
        WorkspaceRestoreMode::Fresh,
    )
    .await
    .unwrap();
    assert_eq!(fresh1.deduped, None);
    let r1 = fresh1.thread_workspace_restore.clone().unwrap();
    assert_eq!(r1.restored_from, WorkspaceRestoredFrom::Fresh);
    assert_eq!(r1.started_from, Some(WorkspaceStartedFrom::Branch));
    assert_eq!(r1.head_sha.0, moved_sha);
    assert!(r1.branch.0.starts_with("feat/conflict-fresh-"));
    assert_ne!(r1.worktree_path.0, wt_path.to_string_lossy());
    assert!(Path::new(&r1.worktree_path.0).join(".git").exists());

    // Card was atomically rebound to the new worktree and branch.
    let card = t.host.store().card(&thread_id).unwrap();
    let ws = card.workspace.unwrap();
    assert_eq!(
        ws.worktree_path.as_deref(),
        Some(r1.worktree_path.0.as_str())
    );
    assert_eq!(ws.branch.as_deref(), Some(r1.branch.0.as_str()));
    assert!(ws.managed);

    // Same clientRequestId replays the cached result with deduped=true (no duplicate worktree).
    let fresh2 = restore_cmd(
        &t.host,
        "fresh-key",
        &thread_id,
        WorkspaceRestoreMode::Fresh,
    )
    .await
    .unwrap();
    assert_eq!(fresh2.deduped, Some(true));
    assert_eq!(fresh2.thread_workspace_restore, Some(r1));
}

#[tokio::test]
async fn refuses_unsafe_path_busy_lease_and_live_run() {
    let dir = tempfile::tempdir().unwrap();
    let t = open_host(dir.path()).await;
    let (repo, _) = make_repo_with_origin(dir.path());
    let project_id = register_project(&t.host, &repo).await;
    let (thread_id, wt_path) =
        start_worktree_thread(&t.host, &project_id, &repo, "feat/guards").await;

    // 1. Lease held (e.g. active run or removal) refuses restore with busy (passing).
    std::fs::remove_dir_all(&wt_path).unwrap();
    let hold = goat2_host::worktree::lease::try_share(&wt_path).unwrap();
    let busy = restore_cmd(
        &t.host,
        "lease-retry-key",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap_err();
    assert_eq!(busy.code, AgentSurfaceErrorCode::Conflict);
    assert_eq!(busy.reason, "busy");
    drop(hold);

    // Same key succeeds once the lease drops (passing refusal).
    let ok = restore_cmd(
        &t.host,
        "lease-retry-key",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap()
    .thread_workspace_restore
    .unwrap();
    assert_eq!(ok.restored_from, WorkspaceRestoredFrom::Branch);

    // 2. Unmanaged path outside GOAT's worktrees folder: recreatable=false, Restore refused,
    //    while Fresh is allowed and moves the thread into a managed worktree.
    let outside = dir.path().join("outside-wt");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-b",
            "feat/unmanaged",
            &outside.to_string_lossy(),
            "main",
        ],
    );
    let existing_strategy: WorkspaceStrategy = serde_json::from_value(serde_json::json!({
        "type": "existing_worktree",
        "worktreePath": outside.to_string_lossy(),
        "branch": "feat/unmanaged",
    }))
    .unwrap();
    let (unmanaged_id, _) =
        start_with_strategy(&t.host, &project_id, &repo, "Unmanaged", existing_strategy).await;
    std::fs::remove_dir_all(&outside).unwrap();

    let st = get_status(&t.host, &unmanaged_id).await;
    assert_eq!(st.state, ThreadWorkspaceState::Missing);
    assert_eq!(st.recreatable, Some(false));

    let refused = restore_cmd(
        &t.host,
        "unmanaged-in-place",
        &unmanaged_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap_err();
    assert_eq!(refused.code, AgentSurfaceErrorCode::FailedPrecondition);
    assert_eq!(refused.reason, "not_a_worktree_thread");

    let fresh = restore_cmd(
        &t.host,
        "unmanaged-fresh",
        &unmanaged_id,
        WorkspaceRestoreMode::Fresh,
    )
    .await
    .unwrap()
    .thread_workspace_restore
    .unwrap();
    assert_eq!(fresh.restored_from, WorkspaceRestoredFrom::Fresh);
    assert!(Path::new(&fresh.worktree_path.0).starts_with(t.data.join("worktrees")));

    // 3. Active run on the thread refuses both Restore and Fresh with busy.
    t.host
        .store()
        .append(
            &thread_id,
            vec![LogEvent::RunStarted(RunStarted {
                run_id: RunId::new("run-live-1"),
                input_ids: vec![],
                generation: 1,
                engine_ref: None,
            })],
        )
        .unwrap();
    let err_r = restore_cmd(&t.host, "live-r", &thread_id, WorkspaceRestoreMode::Restore)
        .await
        .unwrap_err();
    assert_eq!(err_r.code, AgentSurfaceErrorCode::Conflict);
    assert_eq!(err_r.reason, "busy");
    let err_f = restore_cmd(&t.host, "live-f", &thread_id, WorkspaceRestoreMode::Fresh)
        .await
        .unwrap_err();
    assert_eq!(err_f.code, AgentSurfaceErrorCode::Conflict);
    assert_eq!(err_f.reason, "busy");
}

#[tokio::test]
async fn leftover_set_aside_and_sync_setup_script_and_failure_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let t = open_host(dir.path()).await;
    let (repo, _) = make_repo_with_origin(dir.path());
    // Add a sync setup script in goat.json that writes a marker file (and fails if FAIL_SETUP exists).
    let fail_flag = dir.path().join("fail_setup");
    std::fs::write(
        repo.join("goat.json"),
        serde_json::json!({
            "scripts": [{
                "name": "Prepare",
                "command": format!(
                    "if [ -f \"{}\" ]; then exit 7; fi; echo ready > .setup-ran",
                    fail_flag.display()
                ),
                "runOnWorktreeCreate": true,
                "async": false
            }]
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(repo.join(".gitignore"), "ignored.local\n.setup-ran\n").unwrap();
    git(&repo, &["add", "goat.json", ".gitignore"]);
    git(&repo, &["commit", "-q", "-m", "add setup script"]);
    let setup_spec = goat2_host::worktree::setup_script::ProjectScriptSpec {
        id: "Prepare".to_owned(),
        name: "Prepare".to_owned(),
        command: format!(
            "if [ -f \"{}\" ]; then exit 7; fi; echo ready > .setup-ran",
            fail_flag.display()
        ),
        run_on_worktree_create: true,
        run_async: Some(false),
    };
    goat2_host::worktree::setup_script::approve_project_setup_script(
        &t.data,
        &repo,
        &repo,
        &setup_spec,
    )
    .unwrap();

    let project_id = register_project(&t.host, &repo).await;
    let (thread_id, wt_path) =
        start_worktree_thread(&t.host, &project_id, &repo, "feat/setup").await;
    assert!(wt_path.join(".setup-ran").exists());

    // Leave an approval for a different version. Default restore must still execute the
    // current script without consulting the stored digest.
    let mut old_spec = setup_spec.clone();
    old_spec.command = "echo older-version".to_owned();
    goat2_host::worktree::setup_script::approve_project_setup_script(
        &t.data, &repo, &repo, &old_spec,
    )
    .unwrap();

    // Leave only leftover `node_modules/` without `.git`.
    std::fs::remove_dir_all(&wt_path).unwrap();
    std::fs::create_dir_all(wt_path.join("node_modules/pkg")).unwrap();
    std::fs::write(wt_path.join("node_modules/pkg/index.js"), "old\n").unwrap();

    // First restore attempt fails setup -> archives incomplete checkout, returns setup_failed.
    std::fs::write(&fail_flag, "1").unwrap();
    let err = restore_cmd(
        &t.host,
        "setup-fail-1",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, AgentSurfaceErrorCode::Internal);
    assert_eq!(err.reason, "setup_failed");
    assert!(
        err.message.contains("exited with 7"),
        "expected exit code detail: {}",
        err.message
    );

    // Clear failure flag and retry with a new key -> recovers cleanly and runs setup script.
    std::fs::remove_file(&fail_flag).unwrap();
    let ok = restore_cmd(
        &t.host,
        "setup-retry-2",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap()
    .thread_workspace_restore
    .unwrap();
    assert_eq!(ok.restored_from, WorkspaceRestoredFrom::Branch);
    assert_eq!(ok.setup_script, WorkspaceSetupScript::Started);
    assert!(wt_path.join(".setup-ran").exists());
    assert_eq!(
        get_status(&t.host, &thread_id).await.state,
        ThreadWorkspaceState::Present
    );

    // Simulate an interrupted restore (marker present with applied=true on a valid checkout):
    // status reports state="present" with setupIncomplete=true, and Restore resumes leniently.
    let head = git(&wt_path, &["rev-parse", "HEAD"]);
    let pending_dir = t.data.join("worktree-restore-pending");
    std::fs::create_dir_all(&pending_dir).unwrap();
    // Write a legacy marker inside the worktree's git admin dir (supported by restorePending.ts).
    let git_dir = PathBuf::from(git(&wt_path, &["rev-parse", "--absolute-git-dir"]));
    std::fs::write(
        git_dir.join("goat-restore-pending"),
        serde_json::json!({
            "restoredFrom": "branch",
            "headSha": head,
            "snapshotSha": null,
            "snapshotRef": null,
            "applied": true,
        })
        .to_string(),
    )
    .unwrap();
    let interrupted = get_status(&t.host, &thread_id).await;
    assert_eq!(interrupted.state, ThreadWorkspaceState::Present);
    assert_eq!(interrupted.setup_incomplete, Some(true));

    std::fs::remove_file(wt_path.join(".setup-ran")).unwrap();
    let resumed = restore_cmd(
        &t.host,
        "setup-resume-3",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap()
    .thread_workspace_restore
    .unwrap();
    assert_eq!(resumed.restored_from, WorkspaceRestoredFrom::Branch);
    assert_eq!(resumed.setup_script, WorkspaceSetupScript::Started);
    assert!(wt_path.join(".setup-ran").exists());
    let final_st = get_status(&t.host, &thread_id).await;
    assert_eq!(final_st.state, ThreadWorkspaceState::Present);
    assert_eq!(final_st.setup_incomplete, None);
}

#[tokio::test]
async fn review_p1_regressions_oid_validation_pending_cleanup_stale_trash_and_warm_session() {
    let dir = tempfile::tempdir().unwrap();
    let t = open_host(dir.path()).await;
    let (repo, _) = make_repo_with_origin(dir.path());
    let project_id = register_project(&t.host, &repo).await;
    let (thread_id, wt_path) =
        start_worktree_thread(&t.host, &project_id, &repo, "feat/p1-checks").await;
    let git_dir = PathBuf::from(git(&wt_path, &["rev-parse", "--absolute-git-dir"]));
    let head = git(&wt_path, &["rev-parse", "HEAD"]);

    // 1. P1 #4: Crafted flag-like OID in RestorePending marker is rejected with verify_failed.
    let evil_out = dir.path().join("should-not-exist");
    std::fs::write(
        git_dir.join("goat-restore-pending"),
        serde_json::json!({
            "restoredFrom": "snapshot",
            "headSha": head,
            "snapshotSha": format!("--output={}", evil_out.display()),
            "snapshotRef": "refs/goat/snapshots/x",
            "applied": true,
        })
        .to_string(),
    )
    .unwrap();
    let err = restore_cmd(
        &t.host,
        "bad-oid-key",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, AgentSurfaceErrorCode::Internal);
    assert_eq!(err.reason, "verify_failed");
    assert!(!evil_out.exists(), "flag injection must never create files");

    // 2. P1 #5a: applied=false with snapshotSha=null is NOT misreported as present/setupIncomplete.
    std::fs::write(
        git_dir.join("goat-restore-pending"),
        serde_json::json!({
            "restoredFrom": "branch",
            "headSha": head,
            "snapshotSha": null,
            "snapshotRef": null,
            "applied": false,
        })
        .to_string(),
    )
    .unwrap();
    let st = get_status(&t.host, &thread_id).await;
    assert_eq!(st.state, ThreadWorkspaceState::Missing);
    assert_eq!(st.setup_incomplete, None);
    std::fs::remove_file(git_dir.join("goat-restore-pending")).unwrap();

    // 3. P1 #5b: Failed create_worktree (non-leftover files at destination) does NOT leak a
    //    RestorePending marker.
    std::fs::remove_dir_all(&wt_path).unwrap();
    std::fs::create_dir_all(&wt_path).unwrap();
    std::fs::write(wt_path.join("precious.txt"), "keep me\n").unwrap();
    let blocked = restore_cmd(
        &t.host,
        "blocked-files-key",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap_err();
    assert_eq!(blocked.code, AgentSurfaceErrorCode::Internal);
    assert_eq!(blocked.reason, "git_failed");
    // Remove blocking files and manually recreate via git -> status must report Present, not stuck pending!
    std::fs::remove_dir_all(&wt_path).unwrap();
    git(
        &repo,
        &[
            "worktree",
            "add",
            &wt_path.to_string_lossy(),
            "feat/p1-checks",
        ],
    );
    let st_after_manual = get_status(&t.host, &thread_id).await;
    assert_eq!(st_after_manual.state, ThreadWorkspaceState::Present);
    assert_eq!(st_after_manual.setup_incomplete, None);

    // 4. P1 #1: Stale trash entry whose move stamp predates admin dir's gitdir is NOT hijacked.
    let trash_dir = t.data.join("trash").join("worktrees");
    std::fs::create_dir_all(&trash_dir).unwrap();
    let wt_name = wt_path.file_name().unwrap().to_string_lossy().into_owned();
    let stale_trash = trash_dir.join(format!("{wt_name}-20200101T000000Z-deadbeef"));
    std::fs::rename(&wt_path, &stale_trash).unwrap();
    std::fs::write(stale_trash.join("stale_marker.txt"), "old trash\n").unwrap();
    let recovered = restore_cmd(
        &t.host,
        "no-stale-hijack",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap()
    .thread_workspace_restore
    .unwrap();
    assert_eq!(recovered.restored_from, WorkspaceRestoredFrom::Branch);
    assert!(
        !wt_path.join("stale_marker.txt").exists(),
        "stale trash from an earlier lifecycle must never be hijacked"
    );
    assert!(stale_trash.exists());

    // 5. P1 #2: Warm idle engine session is cleanly stopped when starting fresh, so a subsequent
    //    turn spawns a brand-new engine session (process_generation 2) in the newly bound worktree.
    let fresh = restore_cmd(
        &t.host,
        "fresh-stops-warm-session",
        &thread_id,
        WorkspaceRestoreMode::Fresh,
    )
    .await
    .unwrap()
    .thread_workspace_restore
    .unwrap();
    assert_eq!(fresh.restored_from, WorkspaceRestoredFrom::Fresh);
    let send_key = format!("send-after-fresh-{}", uuid::Uuid::new_v4().simple());
    t.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: send_key.clone(),
            client_request_id: send_key,
            thread_id: thread_id.clone(),
            text: "second turn in fresh worktree".into(),
            attachments: None,
            mode: goat2_contracts::InputMode::Followup,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let starts: Vec<u64> = t
            .fake
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                FakeCall::Start {
                    thread_id: tid,
                    process_generation,
                    ..
                } if tid == thread_id => Some(process_generation),
                _ => None,
            })
            .collect();
        if starts.len() >= 2 {
            assert!(
                starts[1] > starts[0],
                "expected a newer process_generation after Fresh restore: {starts:?}"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "expected a fresh engine session after Fresh restore, got starts={starts:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let card_after = wait_card(&t.host, &thread_id, |c| c.active_run_id.is_none()).await;
    assert_eq!(
        card_after.workspace.unwrap().worktree_path.as_deref(),
        Some(fresh.worktree_path.0.as_str())
    );
}

#[tokio::test]
async fn restore_respects_disabled_repository_action_and_runs_stored_setup() {
    let dir = tempfile::tempdir().unwrap();
    let t = open_host(dir.path()).await;
    let (repo, _) = make_repo_with_origin(dir.path());
    let file_marker = dir.path().join("file-action-ran");
    let stored_marker = dir.path().join("stored-action-ran");
    let command = format!("touch '{}'", file_marker.display());
    std::fs::write(repo.join("goat.json"), serde_json::json!({
        "scripts": [{"name":"Prepare", "command":command, "runOnWorktreeCreate":true, "async":false}]
    }).to_string()).unwrap();
    git(&repo, &["add", "goat.json"]);
    git(&repo, &["commit", "-q", "-m", "add setup"]);
    let spec = goat2_host::worktree::setup_script::ProjectScriptSpec {
        id: "Prepare".into(),
        name: "Prepare".into(),
        command,
        run_on_worktree_create: true,
        run_async: Some(false),
    };
    goat2_host::worktree::setup_script::approve_project_setup_script(&t.data, &repo, &repo, &spec)
        .unwrap();
    let project_id = register_project(&t.host, &repo).await;
    let (thread_id, wt) = start_worktree_thread(&t.host, &project_id, &repo, "feat/policy").await;
    assert!(file_marker.exists());
    std::fs::remove_file(&file_marker).unwrap();
    t.host
        .command(ClientFrame::UpdateProject {
            req_id: "disable".into(),
            client_request_id: "disable".into(),
            project_id: project_id.clone(),
            title: None,
            workspace_root: None,
            default_model_selection: None,
            auto_pull: None,
            repository_actions_enabled: Some(false),
            project_icon: None,
            favicon_path: None,
            default_thread_env_mode: None,
            scripts: None,
            member_roots: None,
            secrets: None,
            pinned: None,
            archived: None,
        })
        .await
        .unwrap();
    std::fs::remove_dir_all(&wt).unwrap();
    git(&repo, &["worktree", "prune"]);
    let restored = restore_cmd(
        &t.host,
        "disabled-restore",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap()
    .thread_workspace_restore
    .unwrap();
    assert_eq!(restored.setup_script, WorkspaceSetupScript::None);
    assert!(!file_marker.exists());
    let scripts = serde_json::from_value(serde_json::json!([{
        "id":"stored", "name":"Stored", "command":format!("touch '{}'", stored_marker.display()),
        "icon":"configure", "runOnWorktreeCreate":true, "async":false
    }]))
    .unwrap();
    t.host
        .command(ClientFrame::UpdateProject {
            req_id: "stored".into(),
            client_request_id: "stored".into(),
            project_id,
            title: None,
            workspace_root: None,
            default_model_selection: None,
            auto_pull: None,
            repository_actions_enabled: None,
            project_icon: None,
            favicon_path: None,
            default_thread_env_mode: None,
            scripts: Some(scripts),
            member_roots: None,
            secrets: None,
            pinned: None,
            archived: None,
        })
        .await
        .unwrap();
    std::fs::remove_dir_all(&wt).unwrap();
    git(&repo, &["worktree", "prune"]);
    let restored = restore_cmd(
        &t.host,
        "stored-restore",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap()
    .thread_workspace_restore
    .unwrap();
    assert_eq!(restored.setup_script, WorkspaceSetupScript::Started);
    assert!(stored_marker.exists());
    assert!(!file_marker.exists());
}

#[tokio::test]
async fn corrupt_policy_after_restore_apply_archives_and_retry_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let t = open_host(dir.path()).await;
    let (repo, _) = make_repo_with_origin(dir.path());
    let project_id = register_project(&t.host, &repo).await;
    let (thread_id, wt) =
        start_worktree_thread(&t.host, &project_id, &repo, "feat/policy-error").await;
    std::fs::remove_dir_all(&wt).unwrap();
    git(&repo, &["worktree", "prune"]);
    let policy_path = t.data.join("projects.json");
    let policy = std::fs::read(&policy_path).unwrap();
    std::fs::write(&policy_path, b"{").unwrap();
    let error = restore_cmd(
        &t.host,
        "corrupt-policy",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap_err();
    assert_eq!(error.reason, "setup_failed");
    assert!(error.message.contains("Could not resolve setup script"));
    assert!(
        !wt.exists(),
        "failed strict restore must archive the incomplete checkout"
    );
    std::fs::write(&policy_path, policy).unwrap();
    let restored = restore_cmd(
        &t.host,
        "policy-retry",
        &thread_id,
        WorkspaceRestoreMode::Restore,
    )
    .await
    .unwrap()
    .thread_workspace_restore
    .unwrap();
    assert_eq!(restored.setup_script, WorkspaceSetupScript::None);
    assert!(wt.join("README.md").exists());
}
