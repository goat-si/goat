//! The worktree safety test of goat2-host-core that runs McpHost::project_create and project_update on a
//! whole Host.

use super::git::Git;
use crate::HostMcp as _;
use crate::worktree::prepare::{PrepareExtras, PrepareRequest, prepare_with_approval};
use crate::worktree::setup_script::SetupScriptApproval;
use std::path::{Path, PathBuf};

fn sh(cwd: &Path, args: &[&str]) -> String {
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

async fn strict_prepare(
    git: &Git,
    req: &PrepareRequest,
) -> Result<crate::worktree::prepare::Prepared, crate::worktree::prepare::PreparationFailure> {
    prepare_with_approval(git, req, &SetupScriptApproval::StrictFromDataDir, &|_| {
        Ok(())
    })
    .await
}

#[tokio::test]
async fn bot_mcp_and_restart_cannot_self_approve_while_person_ws_can_approve_and_revoke() {
    use crate::api::{Caller, McpHost, ProjectCreateArgs, ProjectUpdateArgs, WsHost};
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::{ClientFrame, ModelSelection, ThreadId, ThreadKind};
    use std::sync::Arc;

    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&data_dir).unwrap();
    let root = repo(dir.path(), "project");

    let marker = dir.path().join("project-setup-ran");
    let command = format!("echo ok > '{}'", marker.display());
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
    sh(&root, &["commit", "-qm", "add setup"]);

    let open_host = |data: &Path| {
        let (store, _) = LaneAStore::open(data).unwrap();
        let fake = Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        }));
        let opts = HostOptions::new(
            data.to_path_buf(),
            1,
            "ui-token".into(),
            root.display().to_string(),
        );
        let host = Host::open(
            opts,
            Arc::new(store),
            fake,
            StallRecorder::open(data).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host
    };

    // 1. First Host::start on a fresh data_dir persists an empty approved-setup-scripts.json
    //    so the one-time startup migration will never re-run and approve future bot writes.
    let host = open_host(&data_dir);
    host.start(&[]).await.unwrap();
    assert!(
        data_dir
            .join(crate::worktree::setup_script::APPROVED_SETUP_SCRIPTS_FILE)
            .is_file(),
        "first startup must persist empty approval store so migration runs strictly once"
    );

    // Start a live Bot thread so McpHost::project_create and project_update accept its Caller.
    let bot_tid = ThreadId::new("thr-bot-mcp-no-approve");
    let bot_start = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            req_id: "r-bot".into(),
            client_request_id: "bot-start-1".into(),
            kind: ThreadKind::Bot,
            title: Some("Bot".into()),
            bot_id: Some("goat".into()),
            parent: None,
            side_chat_of: None,
            project_id: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some(root.display().to_string()),
            text: Some("create project".into()),
            mode: None,
            workspace_strategy: None,
            machine: None,
        })
        .await
        .unwrap();
    let bot_id = bot_start.thread_id.unwrap_or(bot_tid);
    let run_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let active_run = loop {
        if let Some(run_id) = host.runtime_of(&bot_id).and_then(|rt| rt.active_run) {
            break run_id;
        }
        assert!(
            std::time::Instant::now() < run_deadline,
            "bot run did not start"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };
    let bot_caller = Caller {
        thread_id: bot_id.clone(),
        kind: ThreadKind::Bot,
        run_id: active_run,
        process_generation: 1,
    };

    // 2. Bot MCP project.create AND project.update MUST NOT approve setup scripts.
    let create_args: ProjectCreateArgs = serde_json::from_value(serde_json::json!({
        "clientRequestId": "mcp-bot-create-1",
        "title": "Project",
        "workspaceRoot": root.display().to_string(),
        "scripts": [{
            "id": "setup",
            "name": "Setup",
            "command": command,
            "icon": "play",
            "runOnWorktreeCreate": true,
            "async": false
        }]
    }))
    .unwrap();
    let created_res = host.mcp().project_create(&bot_caller, create_args).await;
    let created_val = match created_res {
        crate::api::SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected bot project_create ok, got {other:?}"),
    };
    let project_id = created_val["id"].as_str().expect("project id").to_owned();

    let update_args: ProjectUpdateArgs = serde_json::from_value(serde_json::json!({
        "clientRequestId": "mcp-bot-update-1",
        "projectId": project_id,
        "scripts": [{
            "id": "setup",
            "name": "Setup",
            "command": command,
            "icon": "play",
            "runOnWorktreeCreate": true,
            "async": false
        }]
    }))
    .unwrap();
    let updated_res = host.mcp().project_update(&bot_caller, update_args).await;
    assert!(
        matches!(updated_res, crate::api::SurfaceResult::Ok { .. }),
        "expected bot project_update ok, got {updated_res:?}"
    );

    let req = PrepareRequest {
        project_title: "Project".into(),
        project_root: root.clone(),
        strategy: serde_json::from_value(serde_json::json!({
            "type": "worktree",
            "baseRef": "main",
            "branch": "proj-bot-unapproved",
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
    let refused = strict_prepare(&Git::default(), &req).await.unwrap_err();
    assert!(
        refused.error.contains("not approved"),
        "bot MCP project_create/update must NOT approve setup scripts: {}",
        refused.error
    );
    assert!(!marker.exists());

    // 3. Restarting the host MUST NOT seed/approve the bot-written project script.
    host.shutdown().await;
    drop(host);
    let host = open_host(&data_dir);
    host.start(&[]).await.unwrap();
    let req_restart = PrepareRequest {
        strategy: serde_json::from_value(serde_json::json!({
            "type": "worktree",
            "baseRef": "main",
            "branch": "proj-bot-unapproved-restart",
            "startFromOrigin": false
        }))
        .unwrap(),
        ..req.clone()
    };
    let refused_after_restart = strict_prepare(&Git::default(), &req_restart)
        .await
        .unwrap_err();
    assert!(
        refused_after_restart.error.contains("not approved"),
        "host restart must NOT auto-approve bot-written scripts: {}",
        refused_after_restart.error
    );
    assert!(!marker.exists());

    // 4. Person-authenticated WS ClientFrame::UpdateProject approves the setup script.
    let ws_update: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_project",
        "reqId": "r-ws-approve-1",
        "clientRequestId": "ws-approve-1",
        "projectId": project_id,
        "scripts": [{
            "id": "setup",
            "name": "Setup",
            "command": command,
            "icon": "play",
            "runOnWorktreeCreate": true,
            "async": false
        }]
    }))
    .unwrap();
    host.command(ws_update).await.unwrap();

    let req_ok = PrepareRequest {
        strategy: serde_json::from_value(serde_json::json!({
            "type": "worktree",
            "baseRef": "main",
            "branch": "proj-approved-1",
            "startFromOrigin": false
        }))
        .unwrap(),
        ..req.clone()
    };
    strict_prepare(&Git::default(), &req_ok).await.unwrap();
    assert!(marker.exists());

    // 5. Updating via person WS with a new setup script updates the persisted SHA-256 approval.
    let marker2 = dir.path().join("project-setup-ran-2");
    let command2 = format!("echo ok2 > '{}'", marker2.display());
    std::fs::write(
        root.join("goat.json"),
        serde_json::json!({
            "scripts": [{
                "name": "Setup",
                "command": command2,
                "runOnWorktreeCreate": true,
                "async": false
            }]
        })
        .to_string(),
    )
    .unwrap();
    sh(&root, &["add", "goat.json"]);
    sh(&root, &["commit", "-qm", "update setup"]);

    let ws_update2: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_project",
        "reqId": "r-ws-approve-2",
        "clientRequestId": "ws-approve-2",
        "projectId": project_id,
        "scripts": [{
            "id": "setup",
            "name": "Setup",
            "command": command2,
            "icon": "play",
            "runOnWorktreeCreate": true,
            "async": false
        }]
    }))
    .unwrap();
    host.command(ws_update2).await.unwrap();

    let req2 = PrepareRequest {
        strategy: serde_json::from_value(serde_json::json!({
            "type": "worktree",
            "baseRef": "main",
            "branch": "proj-approved-2",
            "startFromOrigin": false
        }))
        .unwrap(),
        ..req.clone()
    };
    strict_prepare(&Git::default(), &req2).await.unwrap();
    assert!(marker2.exists());

    // 6. Removing the setup script via person WS (saving non-empty scripts without
    //    `runOnWorktreeCreate`, matching GOAT 1) revokes the stored approval and skips
    //    `goat.json`. Clearing back to `scripts: []` keeps `goat.json` unapproved (never
    //    flipping or auto-approving it).
    let ws_non_setup: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_project",
        "reqId": "r-ws-revoke-3a",
        "clientRequestId": "ws-revoke-3a",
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
    host.command(ws_non_setup).await.unwrap();
    let _ = std::fs::remove_file(&marker2);
    let req3a = PrepareRequest {
        strategy: serde_json::from_value(serde_json::json!({
            "type": "worktree",
            "baseRef": "main",
            "branch": "proj-non-setup-3a",
            "startFromOrigin": false
        }))
        .unwrap(),
        ..req.clone()
    };
    strict_prepare(&Git::default(), &req3a)
        .await
        .expect("non-empty scripts without setup must override goat.json without bricking");
    assert!(
        !marker2.exists(),
        "goat.json setup script must not run when stored scripts override it"
    );

    let ws_clear: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_project",
        "reqId": "r-ws-revoke-3b",
        "clientRequestId": "ws-revoke-3b",
        "projectId": project_id,
        "scripts": []
    }))
    .unwrap();
    host.command(ws_clear).await.unwrap();

    let req3 = PrepareRequest {
        strategy: serde_json::from_value(serde_json::json!({
            "type": "worktree",
            "baseRef": "main",
            "branch": "proj-revoked-3",
            "startFromOrigin": false
        }))
        .unwrap(),
        ..req
    };
    let refused_after_revoke = strict_prepare(&Git::default(), &req3).await.unwrap_err();
    assert!(
        refused_after_revoke.error.contains("not approved"),
        "removed script approval must stay revoked after clearing scripts: {}",
        refused_after_revoke.error
    );
    host.shutdown().await;
}
