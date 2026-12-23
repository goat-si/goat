use super::project_clone::clone_and_register_destination;
use super::project_delete_approval::{
    DeleteApprovalStanding, delete_approval_standing_in, grant_attempt_id,
    project_delete_approval_scope, project_delete_request_id,
};
use super::*;
use crate::HostMcp as _;
use crate::api::{McpHost, WsHost as _};
use crate::core::HostOptions;
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use crate::projects::clone::CloneOptions;
use crate::stall::StallRecorder;
use crate::store::LaneAStore;
use goat2_contracts::{
    ClientFrame, LogEvent, ModelSelection, RequestId, RequestKind, RequestOpened, RequestOrigin,
    RequestOutcome, RunId,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn run_git(dir: &Path, args: &[&str]) {
    let out = goat2_host_testkit::git()
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "GOAT Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "GOAT Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn url_validation_rejects_http_file_and_injections() {
    for bad in [
        "http://example.com/org/repo.git",
        "http://127.0.0.1:8080/sample.git",
        "HTTP://169.254.169.254/latest/meta-data",
        "file:///tmp/repo",
        "file:/tmp/repo",
        "ext::sh -c id",
        "--upload-pack=sh",
        "../escape",
    ] {
        assert!(
            validate_and_normalize_repository(bad).is_err(),
            "must reject {bad}"
        );
    }
    assert_eq!(
        validate_and_normalize_repository("acme/widgets")
            .unwrap()
            .clone_url,
        "https://github.com/acme/widgets.git"
    );
    assert!(validate_and_normalize_repository("https://github.com/acme/widgets.git").is_ok());
    assert!(validate_and_normalize_repository("ssh://git@github.com/acme/widgets.git").is_ok());
    assert!(validate_and_normalize_repository("git@github.com:acme/widgets.git").is_ok());
}

#[test]
fn target_dir_containment_blocks_outside_root_and_symlink_escapes() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let root = base.join("projects");
    let outside = base.join("outside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    // Inside root -> allowed.
    let valid = resolve_contained_target_dir(&root, root.join("my-repo").to_str().unwrap())
        .expect("inside root must succeed");
    assert_eq!(valid, root.join("my-repo"));

    // Targeting root itself -> refused.
    let err_root = resolve_contained_target_dir(&root, root.to_str().unwrap()).unwrap_err();
    assert_eq!(err_root.reason, "target_dir_outside_projects_root");

    // Outside root -> refused.
    let err_out =
        resolve_contained_target_dir(&root, outside.join("repo").to_str().unwrap()).unwrap_err();
    assert_eq!(err_out.reason, "target_dir_outside_projects_root");

    // Symlink inside projects root pointing outside -> refused!
    #[cfg(unix)]
    {
        let link = root.join("escape-link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let err_sym =
            resolve_contained_target_dir(&root, link.join("evil").to_str().unwrap()).unwrap_err();
        assert_eq!(err_sym.reason, "target_dir_outside_projects_root");
    }
}

#[tokio::test]
async fn clone_and_register_destination_clones_real_repo_and_cleans_up_on_reg_failure() {
    let dir = tempfile::tempdir().unwrap();
    // run_git hands these paths to git as arguments, and git for Windows cannot open a verbatim
    // (`\\?\`) one, which canonicalize gives there.
    let base =
        goat2_host_worktree::verbatim::plain_path(&dir.path().canonicalize().unwrap()).into_owned();
    let data = base.join("data");
    let seed = base.join("seed");
    let bare = base.join("sample.git");
    std::fs::create_dir_all(&seed).unwrap();
    run_git(&seed, &["init", "-q", "-b", "main"]);
    std::fs::write(seed.join("README.md"), "hello from bare\n").unwrap();
    run_git(&seed, &["add", "README.md"]);
    run_git(&seed, &["commit", "-q", "-m", "init"]);
    run_git(
        &base,
        &[
            "clone",
            "--bare",
            "-q",
            seed.to_str().unwrap(),
            bare.to_str().unwrap(),
        ],
    );

    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        grant_wait: Duration::ZERO,
        ..HostOptions::new(
            data.clone(),
            1,
            "ui-token".into(),
            base.display().to_string(),
        )
    };
    let (store, _) = LaneAStore::open(&data).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(&data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    let created_bot = host
        .command(ClientFrame::CreateBot {
            runtime_mode: None,
            machine: None,
            req_id: "create-bot-unit".into(),
            client_request_id: "create-bot-unit".into(),
            name: "Clone Bot".into(),
            purpose: "Clones repos".into(),
            face: goat2_contracts::BotFace {
                shape: "circle".into(),
                color: "blue".into(),
                goat: false,
                image_url: None,
                image_crop: None,
            },
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6-astra".into(),
                options: None,
            },
            approved_fallbacks: None,
            final_confirm: None,
        })
        .await
        .unwrap();
    let resp = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "bot-clone".into(),
            client_request_id: "start-bot-clone".into(),
            kind: ThreadKind::Bot,
            title: Some("bot".into()),
            bot_id: created_bot.bot_id,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6-astra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some(base.display().to_string()),
            text: Some("boot".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    let tid = resp.thread_id.unwrap();
    let start = Instant::now();
    let caller = loop {
        if let Some(tok) = fake.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == tid => Some(mcp_token),
            _ => None,
        }) && let Some(grant) = host.mcp().grant(&tok)
            && let Ok(c) = host.mcp().caller(&grant).await
        {
            break c;
        }
        assert!(start.elapsed() < Duration::from_secs(15));
        tokio::time::sleep(Duration::from_millis(10)).await;
    };

    let projects = host.forge_state().projects().as_ref().unwrap().clone();
    let projects_root = projects.named_projects_root();
    let dest = projects_root.join("cloned-ok");

    // 1. Real clone + project registration succeeds.
    let res = clone_and_register_destination(
        &host,
        &caller,
        projects.clone(),
        &projects_root,
        bare.to_str().unwrap(),
        &dest,
        Some("Bare Clone"),
        "unit-clone-1",
        CloneOptions::default(),
    )
    .await;
    let SurfaceResult::Ok { value, .. } = res else {
        panic!("expected ok, got {res:?}");
    };
    assert_eq!(value["project"]["title"], "Bare Clone");
    assert_eq!(
        std::fs::read_to_string(dest.join("README.md")).unwrap(),
        "hello from bare\n"
    );

    // 2. If registration fails after clone succeeds (e.g. duplicate key with mismatched args
    //    on a fresh destination folder), the partial cloned folder is cleaned up!
    let dest_fail = projects_root.join("cloned-cleanup");
    let res_fail = clone_and_register_destination(
        &host,
        &caller,
        projects.clone(),
        &projects_root,
        bare.to_str().unwrap(),
        &dest_fail,
        Some("Different Title"),
        "unit-clone-1",
        CloneOptions::default(),
    )
    .await;
    assert!(
        matches!(res_fail, SurfaceResult::Error { .. }),
        "expected registration failure on key mismatch, got {res_fail:?}"
    );
    assert!(
        !dest_fail.exists(),
        "cloned folder must be cleaned up on registration failure: {}",
        dest_fail.display()
    );

    host.shutdown().await;
}

#[test]
fn project_delete_approval_standing_is_strictly_single_call_and_rejects_session_grants() {
    let thread = ThreadId::new("thr_bot");
    let run = RunId::new("run_1");
    let p1 = ProjectId::new("proj_1");
    let p2 = ProjectId::new("proj_2");

    let scope1 = project_delete_approval_scope("del-1", &p1, false, None);
    let scope1_force = project_delete_approval_scope("del-1", &p1, true, None);
    let scope2 = project_delete_approval_scope("del-2", &p1, false, None);
    let scope_p2 = project_delete_approval_scope("del-1", &p2, false, None);

    let id1 = project_delete_request_id(&thread, &run, &scope1);
    assert!(crate::grants::is_grant_request(&id1));
    assert_ne!(id1, project_delete_request_id(&thread, &run, &scope1_force));
    assert_ne!(id1, project_delete_request_id(&thread, &run, &scope2));
    assert_ne!(id1, project_delete_request_id(&thread, &run, &scope_p2));

    let open_ev = |rid: &RequestId| {
        LogEvent::RequestOpened(RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            opened_at: None,
            computer_use_app: None,
            request_id: rid.clone(),
            run_id: Some(run.clone()),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Delete project?".to_owned(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: Some(RequestOrigin::Engine),
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        })
    };
    let resolve_ev = |rid: &RequestId, outcome: RequestOutcome| {
        LogEvent::RequestResolved(goat2_contracts::RequestResolved {
            request_id: rid.clone(),
            outcome,
            option_id: None,
            text: None,
            answers: None,
        })
    };

    // 1. Fresh scope -> Ask(id1).
    assert_eq!(
        delete_approval_standing_in(&[], &thread, &run, &scope1),
        DeleteApprovalStanding::Ask(id1.clone())
    );

    // 2. AcceptForSession is NOT treated as approval; requires a fresh attempt.
    let session_events = [
        open_ev(&id1),
        resolve_ev(&id1, RequestOutcome::AcceptForSession),
    ];
    let refs: Vec<&LogEvent> = session_events.iter().collect();
    assert_eq!(
        delete_approval_standing_in(&refs, &thread, &run, &scope1),
        DeleteApprovalStanding::Ask(grant_attempt_id(&id1, 1))
    );

    // 3. Explicit Accept approves ONLY scope1 — NOT scope2, scope1_force, or scope_p2.
    let accept_events = [open_ev(&id1), resolve_ev(&id1, RequestOutcome::Accept)];
    let refs: Vec<&LogEvent> = accept_events.iter().collect();
    assert_eq!(
        delete_approval_standing_in(&refs, &thread, &run, &scope1),
        DeleteApprovalStanding::Allowed
    );
    assert!(matches!(
        delete_approval_standing_in(&refs, &thread, &run, &scope2),
        DeleteApprovalStanding::Ask(_)
    ));
    assert!(matches!(
        delete_approval_standing_in(&refs, &thread, &run, &scope1_force),
        DeleteApprovalStanding::Ask(_)
    ));
    assert!(matches!(
        delete_approval_standing_in(&refs, &thread, &run, &scope_p2),
        DeleteApprovalStanding::Ask(_)
    ));

    // 4. Decline refuses this call.
    let decline_events = [open_ev(&id1), resolve_ev(&id1, RequestOutcome::Decline)];
    let refs: Vec<&LogEvent> = decline_events.iter().collect();
    assert_eq!(
        delete_approval_standing_in(&refs, &thread, &run, &scope1),
        DeleteApprovalStanding::Declined
    );
}
