//! Lane mcp-parity-t3 S6 (owner item 2026-12-04, docs/lanes/MCP-T3.md): a thread launched or
//! delegated with an explicit cwd is filed under the registered project that holds that folder, not
//! under the caller's project; the caller's project applies only when no cwd is given.

use super::*;
use goat2_contracts::{ProjectId, ProjectText};
use goat2_host::api::ThreadLaunchArgs;

async fn project(t: &T, key: &str, root: &std::path::Path) -> ProjectId {
    std::fs::create_dir_all(root).unwrap();
    register(t, key, root).await.unwrap()
}

/// Registers a folder that is already there.
async fn register(
    t: &T,
    key: &str,
    root: &std::path::Path,
) -> Result<ProjectId, goat2_host::api::CommandError> {
    t.host
        .command(ClientFrame::CreateProject {
            req_id: format!("r-{key}"),
            client_request_id: format!("p-{key}"),
            title: ProjectText::parse(key).unwrap(),
            workspace_root: Some(ProjectText::parse(&root.display().to_string()).unwrap()),
            create_workspace_root_if_missing: Some(false),
            default_model_selection: None,
            scripts: None,
            machine: None,
        })
        .await
        .map(|done| done.project_created.unwrap().project.id)
}

/// The home folder of whoever runs the tests, by its real path. Registering it writes nothing there.
fn real_home() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    let real = std::fs::canonicalize(home).expect("HOME is a folder");
    Some(goat2_engine_api::verbatim::plain_path(&real).into_owned())
}

fn launch(
    title: &str,
    cwd: Option<&std::path::Path>,
    project_id: Option<&ProjectId>,
) -> ThreadLaunchArgs {
    ThreadLaunchArgs {
        capabilities: None,
        title: title.into(),
        host: None,
        project_id: project_id.cloned(),
        cwd: cwd.map(|c| c.display().to_string()),
        scratch: None,
        generate_title: None,
        model_selection: None,
        runtime_mode: None,
        interaction_mode: None,
        workspace_strategy: None,
        message: None,
        notify_on_completion: None,
        linked: None,
        report_delivery: None,
        client_request_id: None,
        bot_work_kind: None,
        attachments: None,
        parent_thread_id: None,
        job_id: None,
        job_key: None,
        session_key: None,
        job_title: None,
        agent: None,
    }
}

fn launched_project(t: &T, result: &SurfaceResult) -> Option<ProjectId> {
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("not ok: {result:?}")
    };
    let id = ThreadId::new(value["threadId"].as_str().expect("threadId"));
    t.host.store().card(&id).expect("card").project_id
}

#[tokio::test]
async fn a_launch_with_a_cwd_is_filed_under_the_project_that_holds_it() {
    let t = setup(manual()).await;
    let base = t._dir.as_ref().unwrap().path().to_path_buf();
    let home = project(&t, "home", &base.join("home")).await;
    let other = project(&t, "other", &base.join("other")).await;
    std::fs::create_dir_all(base.join("other/crates")).unwrap();
    let a = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r-place-a".into(),
            client_request_id: "place-a".into(),
            kind: ThreadKind::User,
            title: Some("caller".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(selection()),
            runtime_mode: None,
            cwd: Some(base.join("home").display().to_string()),
            text: Some("go".into()),
            mode: None,
            workspace_strategy: None,
            project_id: Some(home.clone()),
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("caller running", || running(&t, &a)).await;
    let me = caller(&t, &a).await;

    // projectId alone starts in that project's folder, never the caller's (#7236).
    let by_id = t
        .host
        .mcp()
        .thread_launch(&me, launch("by id", None, Some(&other)))
        .await;
    assert_eq!(launched_project(&t, &by_id), Some(other.clone()));
    let SurfaceResult::Ok { value, .. } = &by_id else {
        unreachable!()
    };
    assert!(
        value["cwd"].as_str().is_some_and(|c| c.ends_with("other")),
        "{value}"
    );

    let into_other = t
        .host
        .mcp()
        .thread_launch(
            &me,
            launch("into other", Some(&base.join("other/crates")), None),
        )
        .await;
    assert_eq!(launched_project(&t, &into_other), Some(other.clone()));
    let SurfaceResult::Ok { value, .. } = &into_other else {
        unreachable!()
    };
    assert!(
        value["cwd"]
            .as_str()
            .is_some_and(|c| c.ends_with("other/crates")),
        "{value}"
    );
    let no_cwd = t
        .host
        .mcp()
        .thread_launch(&me, launch("no cwd", None, None))
        .await;
    assert_eq!(launched_project(&t, &no_cwd), Some(home.clone()));
    let both = t
        .host
        .mcp()
        .thread_launch(&me, launch("both", Some(&base.join("other")), Some(&other)))
        .await;
    assert_eq!(launched_project(&t, &both), Some(other.clone()));

    // A projectId that disagrees with the cwd names both.
    let clash = t
        .host
        .mcp()
        .thread_launch(&me, launch("clash", Some(&base.join("other")), Some(&home)))
        .await;
    let SurfaceResult::Error { error } = &clash else {
        panic!("clash launched: {clash:?}")
    };
    assert_eq!(error.reason, "invalid_params", "{clash:?}");
    assert!(
        error.message.contains(home.as_str()) && error.message.contains("other"),
        "{clash:?}"
    );

    // task.create files its child the same way.
    let child = t
        .host
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                cwd: Some(base.join("other").display().to_string()),
                ..thread_start_input("work in other")
            },
        )
        .await;
    let child_id = child_id(&child);
    assert_eq!(
        t.host.store().card(&child_id).unwrap().project_id,
        Some(other)
    );

    // The whole home folder is no project unless this host's policy acknowledges it.
    if let Some(user_home) = real_home() {
        let refused = register(&t, "user-home", &user_home).await.unwrap_err();
        assert_eq!(refused.reason, "project_invalid", "{refused:?}");
    }
}

/// A cwd of `~` is placed as this host's home: the projects service expands it, as the engine folder
/// is expanded at creation. The host's policy acknowledges that one folder, as a person would.
#[tokio::test]
async fn a_launch_into_the_tilde_is_filed_under_the_acknowledged_home() {
    let Some(user_home) = real_home() else {
        return;
    };
    let t = setup_with(manual(), |o| {
        let policy = serde_json::json!([{ "root": user_home, "acknowledge_sensitive_root": true }]);
        std::fs::write(o.data_dir.join("workspace-policy.json"), policy.to_string()).unwrap();
    })
    .await;
    let home = register(&t, "user-home", &user_home).await.unwrap();
    let a = start_user_thread(&t, "caller", Some("go")).await;
    eventually("caller running", || running(&t, &a)).await;
    let me = caller(&t, &a).await;
    let tilde = std::path::Path::new("~");
    for (title, named) in [("tilde", None), ("tilde and project", Some(&home))] {
        let launched = t
            .host
            .mcp()
            .thread_launch(&me, launch(title, Some(tilde), named))
            .await;
        assert_eq!(
            launched_project(&t, &launched).as_ref(),
            Some(&home),
            "{title}"
        );
    }
}

/// With the project store unreadable a launch into a project is refused: its folder is unknown, and
/// the caller's folder is not it (#7236).
#[tokio::test]
async fn a_launch_into_a_project_is_refused_while_the_projects_cannot_be_read() {
    let t = setup_with(manual(), |o| {
        std::fs::write(o.data_dir.join("projects.json"), "not json").unwrap();
    })
    .await;
    let a = start_user_thread(&t, "caller", Some("go")).await;
    eventually("caller running", || running(&t, &a)).await;
    let me = caller(&t, &a).await;
    let refused = t
        .host
        .mcp()
        .thread_launch(&me, launch("lost", None, Some(&ProjectId::new("b"))))
        .await;
    let SurfaceResult::Error { error } = &refused else {
        panic!("launched: {refused:?}")
    };
    assert_eq!(error.reason, "projects_unavailable", "{refused:?}");
}

fn git(cwd: &std::path::Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .args([
            "-c",
            "user.name=GOAT Test",
            "-c",
            "user.email=test@goat.invalid",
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
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A repository with an uncommitted change, and a running thread that works in it.
async fn caller_in_dirty_repository(t: &T) -> (std::path::PathBuf, Caller) {
    let root = t._dir.as_ref().unwrap().path().join("repo");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(
        root.join("README.md"),
        "base
",
    )
    .unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "init"]);
    std::fs::write(
        root.join("README.md"),
        "in progress
",
    )
    .unwrap();
    let me = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r-snapshot-caller".into(),
            client_request_id: "snapshot-caller".into(),
            kind: ThreadKind::User,
            title: Some("caller".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(selection()),
            runtime_mode: None,
            cwd: Some(root.display().to_string()),
            text: Some("go".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("caller running", || running(t, &me)).await;
    (root, caller(t, &me).await)
}

fn instructions(t: &T, id: &ThreadId) -> String {
    let started: Vec<ThreadId> = t
        .fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::Start { thread_id, .. } => Some(thread_id),
            _ => None,
        })
        .collect();
    let at = started.iter().position(|s| s == id).expect("started");
    t.fake.start_instructions()[at]
        .clone()
        .and_then(|i| i.append_system_prompt)
        .unwrap_or_default()
}

/// A read or verify thread launched with `snapshot` runs in its own copy of the caller's checkout,
/// uncommitted changes included, and is told so; the caller's checkout stays as it was.
#[tokio::test]
async fn a_snapshot_launch_works_in_its_own_copy_of_the_callers_checkout() {
    let t = setup(manual()).await;
    let (root, me) = caller_in_dirty_repository(&t).await;
    let status = git(&root, &["status", "--porcelain"]);
    let mut args = launch("verify", Some(&root), None);
    args.workspace_strategy =
        Some(serde_json::from_value(serde_json::json!({"type": "snapshot"})).unwrap());
    args.message = Some("Run the tests.".into());
    let launched = t.host.mcp().thread_launch(&me, args).await;
    let SurfaceResult::Ok { value, .. } = &launched else {
        panic!("not launched: {launched:?}")
    };
    let id = ThreadId::new(value["threadId"].as_str().unwrap());
    eventually("snapshot thread running", || running(&t, &id)).await;
    let card = t.host.store().card(&id).unwrap();
    let folder = std::path::PathBuf::from(card.resolved_cwd());
    assert_ne!(folder, root);
    assert_eq!(
        std::fs::read_to_string(folder.join("README.md")).unwrap(),
        "in progress
"
    );
    std::fs::write(
        folder.join("README.md"),
        "child edit
",
    )
    .unwrap();
    std::fs::write(
        folder.join("new"),
        "child file
",
    )
    .unwrap();
    assert_eq!(git(&root, &["status", "--porcelain"]), status);
    assert_eq!(
        std::fs::read_to_string(root.join("README.md")).unwrap(),
        "in progress
"
    );
    let prompt = instructions(&t, &id);
    assert!(prompt.contains("<workspace_snapshot>"), "{prompt}");
    assert!(prompt.contains(&root.display().to_string()), "{prompt}");
    assert!(!prompt.contains("<shared_workspace>"), "{prompt}");
}

/// A launch into the caller's own checkout still runs there with the caller's mode; its session is
/// reminded that another thread works in the same files. The caller itself is not.
#[tokio::test]
async fn a_launch_into_the_callers_checkout_runs_there_with_a_reminder() {
    let t = setup(manual()).await;
    let (root, me) = caller_in_dirty_repository(&t).await;
    let mut args = launch("shared", Some(&root), None);
    args.message = Some("Look around.".into());
    let launched = t.host.mcp().thread_launch(&me, args).await;
    let SurfaceResult::Ok { value, .. } = &launched else {
        panic!("not launched: {launched:?}")
    };
    let id = ThreadId::new(value["threadId"].as_str().unwrap());
    eventually("shared thread running", || running(&t, &id)).await;
    let card = t.host.store().card(&id).unwrap();
    assert_eq!(card.resolved_cwd(), root.to_string_lossy());
    assert_eq!(card.engine.runtime_mode.as_str(), "full-access");
    assert!(instructions(&t, &id).contains("<shared_workspace>"));
    assert!(!instructions(&t, &me.thread_id).contains("<shared_workspace>"));
}

#[tokio::test]
async fn a_snapshot_launch_refuses_scratch_and_a_folder_without_a_repository() {
    let t = setup(manual()).await;
    let (root, me) = caller_in_dirty_repository(&t).await;
    let plain = t._dir.as_ref().unwrap().path().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let before = t.host.store().cards().len();
    for (cwd, scratch, reason) in [
        (&root, Some(true), "invalid_params"),
        (&plain, None, "target_required"),
    ] {
        let mut args = launch("refused", Some(cwd), None);
        args.scratch = scratch;
        args.workspace_strategy =
            Some(serde_json::from_value(serde_json::json!({"type": "snapshot"})).unwrap());
        let refused = t.host.mcp().thread_launch(&me, args).await;
        let SurfaceResult::Error { error } = &refused else {
            panic!("launched: {refused:?}")
        };
        assert_eq!(error.reason, reason, "{refused:?}");
    }
    assert_eq!(t.host.store().cards().len(), before);
}
