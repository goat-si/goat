//! The restore's setup script (project scripts and the `goat.json` fallback).

use super::*;

/// When opted in (`GOAT2_ENFORCE_SETUP_SCRIPT_DIGEST=1`), verifies a restore setup script against
/// the host's SHA-256 approval store. Restore has no approval card, so unlike a new worktree
/// thread's preparation (`prepare.rs`, on by default) it does not enforce unless opted in.
pub fn verify_restore_setup_script(
    data_dir: &Path,
    project_root: &Path,
    worktree_path: &Path,
    script: &ProjectScriptSpec,
) -> Result<(), String> {
    use crate::worktree::setup_script::{
        ApprovedScriptDigests, setup_script_digest_enforcement_env_opted_in,
        verify_setup_script_digest_for_project,
    };
    if !setup_script_digest_enforcement_env_opted_in() {
        return Ok(());
    }
    let approved = ApprovedScriptDigests::load_from_data_dir(data_dir)
        .map_err(|err| format!("Setup script refused by SHA-256 verification gate: {err}"))?;
    verify_setup_script_digest_for_project(project_root, worktree_path, script, &approved)
        .map(|_| ())
        .map_err(|err| format!("Setup script refused by SHA-256 verification gate: {err}"))
}

#[allow(clippy::too_many_arguments)] // reason: the setup script runner's inputs, passed through unchanged
pub async fn run_restore_setup(
    data_dir: &Path,
    shell: &Path,
    script: &ProjectScriptSpec,
    file_source: bool,
    project_root: &Path,
    worktree: &Path,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    started_tx: Option<tokio::sync::oneshot::Sender<std::io::Result<()>>>,
) -> std::io::Result<crate::worktree::setup_script::SetupCompletion> {
    let home = std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let scratch = home.as_deref().and_then(|h| {
        crate::worktree::directory::resolve_worktree_scratch_dir(Some(h), worktree, worktree).ok()
    });
    let opts = SetupScriptEnvOptions {
        scratch_dir: scratch.as_deref(),
        home: home.as_deref(),
    };
    run_setup_script_guarded_with_started(
        shell,
        script,
        project_root,
        worktree,
        &opts,
        on_line,
        SetupScriptGuardOptions {
            cancel: None,
            file_policy_data_dir: file_source.then_some(data_dir),
            started_tx,
        },
    )
    .await
}

#[cfg(all(test, unix))]
pub mod repository_policy_tests {
    use super::*;
    use crate::worktree::setup_script::resolve_project_setup_with_source;

    #[tokio::test]
    async fn captured_repository_setup_is_refused_after_policy_change() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        let data = temp.path().join("data");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(root.join("goat.json"), r#"{"scripts":[{"name":"setup","command":"touch sentinel","runOnWorktreeCreate":true,"async":false}]}"#).unwrap();
        let mut project = serde_json::json!({
            "id":"p", "title":"p", "workspaceRoot":root.to_str().unwrap(),
            "defaultModelSelection":null, "scripts":[], "createdAt":"2026-01-01T00:00:00Z",
            "updatedAt":"2026-01-01T00:00:00Z", "deletedAt":null
        });
        let write_project = |p: &serde_json::Value| {
            std::fs::write(
                data.join("projects.json"),
                serde_json::json!({"version":1,"projects":[p]}).to_string(),
            )
            .unwrap();
        };
        write_project(&project);
        let (script, file_source) = resolve_project_setup_with_source(&data, &root, &root)
            .unwrap()
            .unwrap();
        assert!(file_source);
        crate::worktree::setup_script::approve_project_setup_script(&data, &root, &root, &script)
            .unwrap();
        project["repositoryActionsEnabled"] = false.into();
        write_project(&project);
        assert!(
            resolve_project_setup_with_source(&data, &root, &root)
                .unwrap()
                .is_none()
        );
        let result = run_restore_setup(
            &data,
            Path::new("/bin/sh"),
            &script,
            file_source,
            &root,
            &root,
            Arc::new(|_| {}),
            None,
        )
        .await;
        assert!(result.is_err());
        assert!(!root.join("sentinel").exists());
    }
}
