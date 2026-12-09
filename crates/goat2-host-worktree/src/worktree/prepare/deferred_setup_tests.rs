use super::super::setup_script::{approve_project_setup_script, resolve_setup_script_for_project};
use super::*;

#[tokio::test]
async fn deferred_setup_refuses_unapproved_then_runs_and_reports_exit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(root.join("goat.json"), r#"{"scripts":[{"name":"Setup","command":"echo ready; exit 3","runOnWorktreeCreate":true,"async":false}]}"#).unwrap();
    let req = PrepareRequest {
        project_title: "repo".into(),
        project_root: root.clone(),
        strategy: WorkspaceStrategy::Root { branch: None },
        default_dir: data.join("worktrees"),
        worktrees_directory: String::new(),
        home: Some(dir.path().to_owned()),
        shell: PathBuf::from("/bin/sh"),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };
    let refused = run_deferred_setup(&root, &req).await.unwrap_err();
    assert!(refused.error.contains("not approved"));
    let script = resolve_setup_script_for_project(&data, &root, &root).unwrap();
    approve_project_setup_script(&data, &root, &root, &script).unwrap();
    match run_deferred_setup(&root, &req).await.unwrap() {
        SetupOutcome::Completed {
            script_name,
            exit_code,
            output_tail,
        } => {
            assert_eq!(script_name, "Setup");
            assert_eq!(exit_code, 3);
            assert!(output_tail.contains("ready"));
        }
        other => panic!("unexpected outcome: {other:?}"),
    }
}

#[tokio::test]
async fn deferred_async_setup_reports_spawn_failure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(root.join("goat.json"), r#"{"scripts":[{"name":"Setup","command":"true","runOnWorktreeCreate":true,"async":true}]}"#).unwrap();
    let req = PrepareRequest {
        project_title: "repo".into(),
        project_root: root.clone(),
        strategy: WorkspaceStrategy::Root { branch: None },
        default_dir: data.join("worktrees"),
        worktrees_directory: String::new(),
        home: Some(dir.path().to_owned()),
        shell: dir.path().join("missing-shell"),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    };
    let script = resolve_setup_script_for_project(&data, &root, &root).unwrap();
    approve_project_setup_script(&data, &root, &root, &script).unwrap();
    assert!(
        run_deferred_setup(&root, &req)
            .await
            .unwrap_err()
            .error
            .contains("did not start")
    );
}
