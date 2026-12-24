//! Lane mcp-parity-t3 S6 (owner item 2026-12-04, docs/lanes/MCP-T3.md): a thread launched or
//! delegated with an explicit cwd is filed under the registered project that holds that folder, not
//! under the caller's project; the caller's project applies only when no cwd is given.

use super::*;
use goat2_contracts::{ProjectId, ProjectText};
use goat2_host::api::ThreadLaunchArgs;

async fn project(t: &T, key: &str, root: &std::path::Path) -> ProjectId {
    std::fs::create_dir_all(root).unwrap();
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
        .unwrap()
        .project_created
        .unwrap()
        .project
        .id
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

    // A cwd of `~` is placed as this host's home (the projects service expands it, as the engine
    // folder is expanded at creation). Registering the home folder writes nothing into it.
    if let Some(real_home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        let user_home = project(&t, "user-home", std::path::Path::new(&real_home)).await;
        let tilde = t
            .host
            .mcp()
            .thread_launch(
                &me,
                ThreadLaunchArgs {
                    capabilities: None,
                    cwd: Some("~".into()),
                    ..launch("tilde", None, Some(&user_home))
                },
            )
            .await;
        assert_eq!(launched_project(&t, &tilde), Some(user_home));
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
