//! Caller-side Git repository inference and remote worktree strategy resolution for
//! `thread.launch` and `task.create`, plus pure `task.create` helpers.

use std::path::Path;

use goat2_contracts::{
    GitRefName, HttpsRepoUrl, ProviderOptionSelection, ThreadStartMcpIsolation,
    ThreadStartMcpOptions, WorkspaceStrategy,
};
use goat2_host_projects::clone::{CloneProtocol, clone_url_for_protocol};
use goat2_host_projects::repository_identity::strip_remote_credentials;
use goat2_host_worktree::git::{Git, GitOptions};
use goat2_host_worktree::managed_repo::{
    managed_common_bare_root, null_hooks_path, read_managed_canonical_url,
};
use serde_json::{Value, json};

use crate::api::{ErrorCode, SurfaceResult};

use super::validate_worktree_repo_source_args;

/// Sanitized remote repository URL and optional origin-tracked branch inferred from the caller's
/// local Git checkout on the origin host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InferredRemoteRepo {
    pub repo_url: HttpsRepoUrl,
    pub tracked_branch: Option<GitRefName>,
}

fn is_dotless_scp_or_local(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('/')
        || trimmed.starts_with("./")
        || trimmed.starts_with("../")
        || trimmed.starts_with('~')
        || trimmed.starts_with("file://")
        || trimmed.starts_with("FILE://")
    {
        return true;
    }
    if trimmed.as_bytes().get(1) == Some(&b':') && trimmed.as_bytes()[0].is_ascii_alphabetic() {
        return true;
    }
    if !trimmed.contains("://") {
        // SCP form `[user@]host:path`: reject dotless hostnames (git `insteadOf` shorthands like `github:org/repo`).
        if let Some((before_colon, _)) = trimmed.split_once(':') {
            let host = before_colon
                .rsplit_once('@')
                .map_or(before_colon, |(_, h)| h);
            if !host.contains('.') {
                return true;
            }
        } else {
            return true;
        }
    }
    false
}

/// Converts a configured Git remote URL (HTTPS or SSH/SCP, possibly containing credentials) into
/// a strict, credential-free, public-routable [HttpsRepoUrl]. Rejects `insteadOf` shorthands,
/// local paths, `file://`, custom SSH ports, and private/loopback/SSRF hosts.
pub fn sanitize_origin_url_to_https(raw: &str) -> Option<HttpsRepoUrl> {
    let trimmed = raw.trim();
    if is_dotless_scp_or_local(trimmed) {
        return None;
    }
    let stripped = strip_remote_credentials(trimmed);
    let https = clone_url_for_protocol(&stripped, CloneProtocol::Https)?;
    HttpsRepoUrl::parse(&https)
}

fn isolated_git_options() -> GitOptions<'static> {
    GitOptions {
        env: vec![
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("GIT_CONFIG_GLOBAL".into(), null_hooks_path().into()),
        ],
        allow_non_zero_exit: true,
        isolate_git_config: true,
        ..Default::default()
    }
}

fn parse_null_config_values(stdout: &str) -> Option<Vec<String>> {
    if stdout.is_empty() {
        return Some(Vec::new());
    }
    let body = stdout.strip_suffix('\0')?;
    Some(body.split('\0').map(str::to_owned).collect())
}

/// Probes the caller thread's local working directory using isolated Git configuration (never
/// trusting global `insteadOf` rewrites or hooks) to infer a public HTTPS `origin` URL and
/// origin-tracked current branch for remote managed worktree bootstrap.
pub async fn infer_caller_remote_repo(data_dir: &Path, cwd: &Path) -> Option<InferredRemoteRepo> {
    let git = Git::new("git");

    // 1. If the caller itself runs inside a verified managed bare-repo linked worktree, read the
    //    bare repo's canonical URL directly.
    let managed_url = if let Some(bare_root) = managed_common_bare_root(data_dir, cwd) {
        let bare_git = git.for_bare_repo(&bare_root);
        read_managed_canonical_url(&bare_git, &bare_root).await
    } else {
        None
    };

    // 2. Otherwise read strictly from the repository's local config (`remote.origin.url`).
    let repo_url = match managed_url {
        Some(url) => url,
        None => {
            let out = git
                .run(
                    "remote_dispatch.infer_origin",
                    cwd,
                    &[
                        "config",
                        "--local",
                        "--null",
                        "--get-all",
                        "remote.origin.url",
                    ],
                    isolated_git_options(),
                )
                .await
                .ok()?;
            if !out.success() || out.stdout_truncated || out.stdout_unfinished {
                return None;
            }
            let vals = parse_null_config_values(&out.stdout)?;
            if vals.len() != 1 {
                return None;
            }
            sanitize_origin_url_to_https(&vals[0])?
        }
    };

    // 3. Infer current branch ONLY when `refs/remotes/origin/<branch>` exists locally; otherwise
    //    leave `base_ref: None` so the peer checks out `origin/<default_branch>`.
    let tracked_branch = async {
        let sym = git
            .run(
                "remote_dispatch.infer_branch",
                cwd,
                &["symbolic-ref", "--quiet", "--short", "HEAD"],
                isolated_git_options(),
            )
            .await
            .ok()?;
        if !sym.success() || sym.stdout_truncated || sym.stdout_unfinished {
            return None;
        }
        let branch_name = sym.stdout.trim();
        let parsed = GitRefName::parse(branch_name)?;
        let remote_ref = format!("refs/remotes/origin/{branch_name}");
        let verify = git
            .run(
                "remote_dispatch.verify_origin_branch",
                cwd,
                &["show-ref", "--verify", "--quiet", &remote_ref],
                isolated_git_options(),
            )
            .await
            .ok()?;
        verify.success().then_some(parsed)
    }
    .await;

    Some(InferredRemoteRepo {
        repo_url,
        tracked_branch,
    })
}

/// The repository of the checkout at `cwd` and its current branch, for grouping and display: the `origin` URL when it is a
/// public HTTPS or SSH one, and the branch whether or not it was pushed. None when `cwd` is in no Git checkout.
pub async fn checkout_identity(
    data_dir: &Path,
    cwd: &Path,
) -> Option<(Option<HttpsRepoUrl>, Option<String>)> {
    let git = Git::new("git");
    let head = git
        .run(
            "external_jobs.branch",
            cwd,
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
            isolated_git_options(),
        )
        .await
        .ok()?;
    let branch = (head.success() && !head.stdout_truncated && !head.stdout_unfinished)
        .then(|| head.stdout.trim().to_owned())
        .filter(|branch| !branch.is_empty());
    let inferred = infer_caller_remote_repo(data_dir, cwd).await;
    // A detached HEAD of a checkout without a public origin tells nothing to group by.
    (branch.is_some() || inferred.is_some()).then(|| (inferred.map(|repo| repo.repo_url), branch))
}

/// Returns true when a remote `thread.launch` should attempt caller-repo inference before
/// checking `require_remote_launch_folder`.
pub fn should_infer_remote_launch_repo(
    project_id: Option<&goat2_contracts::ProjectId>,
    cwd: Option<&str>,
    scratch: Option<bool>,
    workspace_strategy: Option<&WorkspaceStrategy>,
) -> bool {
    let has_cwd = cwd.is_some_and(|c| !c.trim().is_empty());
    if project_id.is_some() || has_cwd || scratch == Some(true) {
        return false;
    }
    matches!(
        workspace_strategy,
        Some(WorkspaceStrategy::Worktree {
            repo_url: None,
            github_repo: None,
            ..
        })
    )
}

/// Returns true when a remote `task.create` should attempt caller-repo inference.
pub fn should_infer_remote_task_repo(
    cwd: Option<&str>,
    isolation: Option<ThreadStartMcpIsolation>,
    workspace_strategy: Option<&WorkspaceStrategy>,
) -> bool {
    if cwd.is_some_and(|c| !c.trim().is_empty()) {
        return false;
    }
    match workspace_strategy {
        Some(WorkspaceStrategy::Worktree {
            repo_url: None,
            github_repo: None,
            ..
        }) => true,
        Some(_) => false,
        None => isolation == Some(ThreadStartMcpIsolation::Worktree),
    }
}

/// Populates an inferred `repo_url`, optional tracked `base_ref`, and `start_from_origin: Some(true)`
/// into a source-less `WorkspaceStrategy::Worktree`.
pub fn apply_inferred_worktree_strategy(
    workspace_strategy: Option<WorkspaceStrategy>,
    inferred: Option<InferredRemoteRepo>,
) -> Option<WorkspaceStrategy> {
    match (workspace_strategy, inferred) {
        (
            Some(WorkspaceStrategy::Worktree {
                base_ref,
                branch,
                start_from_origin,
                submodules,
                repo_url: None,
                github_repo: None,
            }),
            Some(info),
        ) => Some(WorkspaceStrategy::Worktree {
            base_ref: base_ref.or(info.tracked_branch),
            branch,
            start_from_origin: start_from_origin.or(Some(true)),
            submodules,
            repo_url: Some(info.repo_url),
            github_repo: None,
        }),
        (strategy, _) => strategy,
    }
}

/// Resolves the outbound `WorkspaceStrategy` for a remote `task.create`, honoring explicit
/// `workspaceStrategy`, auto-inferring the caller's git repo when `cwd` is omitted for a worktree,
/// and failing closed with `remote_target_folder_required` when no remote repo can be determined.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP dispatch error type across remote_dispatch
pub fn resolve_remote_task_workspace_strategy(
    cwd: Option<&str>,
    isolation: Option<ThreadStartMcpIsolation>,
    workspace_strategy: Option<WorkspaceStrategy>,
    inferred: Option<InferredRemoteRepo>,
) -> Result<Option<WorkspaceStrategy>, SurfaceResult> {
    validate_worktree_repo_source_args(None, cwd, None, workspace_strategy.as_ref())?;
    if isolation == Some(ThreadStartMcpIsolation::Shared)
        && matches!(
            workspace_strategy,
            Some(
                WorkspaceStrategy::Worktree { .. }
                    | WorkspaceStrategy::ExistingWorktree { .. }
                    | WorkspaceStrategy::Snapshot {}
            )
        )
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "isolation 'shared' conflicts with a worktree workspaceStrategy.",
            false,
        ));
    }
    if isolation == Some(ThreadStartMcpIsolation::Worktree)
        && matches!(workspace_strategy, Some(WorkspaceStrategy::Root { .. }))
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "isolation 'worktree' conflicts with workspaceStrategy type 'root'.",
            false,
        ));
    }
    let has_cwd = cwd.is_some_and(|c| !c.trim().is_empty());
    if let Some(strategy) = workspace_strategy {
        if matches!(strategy, WorkspaceStrategy::Snapshot {}) {
            super::require_remote_launch_folder(None, cwd, None, Some(&strategy))?;
        }
        if matches!(
            strategy,
            WorkspaceStrategy::Worktree {
                repo_url: None,
                github_repo: None,
                ..
            }
        ) && !has_cwd
        {
            let resolved = apply_inferred_worktree_strategy(Some(strategy), inferred);
            if resolved
                .as_ref()
                .is_some_and(WorkspaceStrategy::has_repo_source)
            {
                return Ok(resolved);
            }
            return Err(remote_worktree_repo_required_error("task.create"));
        }
        return Ok(Some(strategy));
    }
    match isolation {
        Some(ThreadStartMcpIsolation::Worktree) if has_cwd => {
            Ok(Some(WorkspaceStrategy::Worktree {
                base_ref: GitRefName::parse("HEAD"),
                branch: None,
                start_from_origin: Some(false),
                submodules: None,
                repo_url: None,
                github_repo: None,
            }))
        }
        Some(ThreadStartMcpIsolation::Worktree) => match inferred {
            Some(info) => Ok(Some(WorkspaceStrategy::Worktree {
                base_ref: info.tracked_branch,
                branch: None,
                start_from_origin: Some(true),
                submodules: None,
                repo_url: Some(info.repo_url),
                github_repo: None,
            })),
            None => Err(remote_worktree_repo_required_error("task.create")),
        },
        Some(ThreadStartMcpIsolation::Shared) | None => Ok(None),
    }
}

fn remote_worktree_repo_required_error(tool: &str) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::InvalidRequest,
        "remote_target_folder_required",
        format!(
            "{tool} with a remote worktree could not infer a public Git origin remote from the caller's workspace. Pass workspaceStrategy: {{ type: \"worktree\", githubRepo: \"owner/repo\" }} (or repoUrl), or pass cwd on the target host."
        ),
        false,
    )
}

/// Shapes a local `thread.start` response into `task.create`'s contract (moved out of
/// `goat2-host-mcp-dispatch/src/mcp/remote_dispatch/task_create.rs` unchanged).
pub fn local_task_result(
    mut result: SurfaceResult,
    role: Option<goat2_contracts::ThreadStartMcpRole>,
) -> SurfaceResult {
    if let SurfaceResult::Ok {
        value: Value::Object(ref mut out),
        ..
    } = result
        && let Some(started) = out.get("started").and_then(Value::as_object).cloned()
        && let Some(id) = started.get("childThreadId").cloned()
    {
        out.insert("taskId".into(), id.clone());
        out.insert("childThreadId".into(), id);
        for key in ["link", "providerInstanceId", "model", "options"] {
            if let Some(value) = started.get(key) {
                out.insert(key.into(), value.clone());
            }
        }
        if let Some(role) = role {
            out.insert("role".into(), json!(role));
        }
        let wait = out.get("wait").unwrap_or(&Value::Null);
        let released = out
            .get("released")
            .or_else(|| wait.get("released"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let child_result = out.get("result").or_else(|| wait.get("result"));
        let status = match released.as_deref() {
            Some("completed") => child_result
                .and_then(|r| r.get("status"))
                .cloned()
                .unwrap_or(json!("completed")),
            Some("cancelled") => json!("cancelled"),
            _ => json!("running"),
        };
        if let Some(run_id) = child_result.and_then(|r| r.get("childRunId")).cloned() {
            out.insert("childRunId".into(), run_id);
        }
        out.insert("status".into(), status);
        if !matches!(released.as_deref(), Some("completed" | "cancelled")) {
            out.insert(
                "next".into(),
                json!(
                    "Completion wakes this thread. Do not wait on it or poll it. Continue other work, and end your turn when none is left."
                ),
            );
        }
    }
    result
}

/// Converts `ThreadStartMcpOptions` into a flat list of `ProviderOptionSelection` (moved out of
/// `goat2-host-mcp-dispatch/src/mcp/remote_dispatch/task_create.rs` unchanged).
pub fn options_to_vec(opts: &ThreadStartMcpOptions) -> Vec<ProviderOptionSelection> {
    match opts {
        ThreadStartMcpOptions::List(list) => list.clone(),
        ThreadStartMcpOptions::Map(map) => map
            .iter()
            .map(|(id, value)| ProviderOptionSelection {
                id: id.clone(),
                value: value.clone(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_https_credentials_and_converts_ssh_scp_to_https() {
        assert_eq!(
            sanitize_origin_url_to_https(
                "https://user:ghp_secret@github.com/goat-si/goat.git?x=1#y"
            )
            .map(|u| u.as_str().to_owned()),
            Some("https://github.com/goat-si/goat.git".into())
        );
        assert_eq!(
            sanitize_origin_url_to_https("git@github.com:goat-si/goat.git")
                .map(|u| u.as_str().to_owned()),
            Some("https://github.com/goat-si/goat.git".into())
        );
        assert_eq!(
            sanitize_origin_url_to_https("ssh://git@github.com/lidge-jun/opencodex.git")
                .map(|u| u.as_str().to_owned()),
            Some("https://github.com/lidge-jun/opencodex.git".into())
        );
    }

    #[test]
    fn rejects_insteadof_shorthands_local_paths_and_private_hosts() {
        assert!(sanitize_origin_url_to_https("github:goat-si/goat.git").is_none());
        assert!(sanitize_origin_url_to_https("/srv/git/goat.git").is_none());
        assert!(sanitize_origin_url_to_https("file:///srv/git/goat.git").is_none());
        assert!(sanitize_origin_url_to_https("https://localhost/org/repo.git").is_none());
        assert!(sanitize_origin_url_to_https("https://127.0.0.1/org/repo.git").is_none());
        assert!(sanitize_origin_url_to_https("https://10.0.0.5/org/repo.git").is_none());
        assert!(sanitize_origin_url_to_https("ssh://git@github.com:2222/org/repo.git").is_none());
    }

    #[test]
    fn resolves_remote_task_worktree_with_auto_infer_and_fails_closed_without_repo() {
        let inferred = InferredRemoteRepo {
            repo_url: HttpsRepoUrl::parse("https://github.com/goat-si/goat.git").unwrap(),
            tracked_branch: GitRefName::parse("goat2"),
        };
        let resolved = resolve_remote_task_workspace_strategy(
            None,
            Some(ThreadStartMcpIsolation::Worktree),
            None,
            Some(inferred),
        )
        .unwrap();
        assert_eq!(
            resolved,
            Some(WorkspaceStrategy::Worktree {
                base_ref: GitRefName::parse("goat2"),
                branch: None,
                start_from_origin: Some(true),
                submodules: None,
                repo_url: HttpsRepoUrl::parse("https://github.com/goat-si/goat.git"),
                github_repo: None,
            })
        );

        let err = resolve_remote_task_workspace_strategy(
            None,
            Some(ThreadStartMcpIsolation::Worktree),
            None,
            None,
        )
        .unwrap_err();
        match err {
            SurfaceResult::Error { error } => {
                assert_eq!(error.reason, "remote_target_folder_required");
                assert!(error.message.contains("githubRepo"));
            }
            other => panic!("expected remote_target_folder_required, got {other:?}"),
        }

        // Conflicting isolation + workspaceStrategy refused
        let conflict = resolve_remote_task_workspace_strategy(
            None,
            Some(ThreadStartMcpIsolation::Shared),
            Some(WorkspaceStrategy::Worktree {
                base_ref: None,
                branch: None,
                start_from_origin: None,
                submodules: None,
                repo_url: None,
                github_repo: goat2_contracts::GithubRepoSlug::parse("goat-si/goat"),
            }),
            None,
        )
        .unwrap_err();
        match conflict {
            SurfaceResult::Error { error } => assert_eq!(error.reason, "invalid_params"),
            other => panic!("expected invalid_params, got {other:?}"),
        }

        // Conflicting isolation 'worktree' + workspaceStrategy 'root' refused
        let root_conflict = resolve_remote_task_workspace_strategy(
            Some("/repo"),
            Some(ThreadStartMcpIsolation::Worktree),
            Some(WorkspaceStrategy::Root { branch: None }),
            None,
        )
        .unwrap_err();
        match root_conflict {
            SurfaceResult::Error { error } => assert_eq!(error.reason, "invalid_params"),
            other => panic!("expected invalid_params, got {other:?}"),
        }
    }

    #[test]
    fn a_remote_task_snapshot_needs_a_cwd_and_is_never_shared() {
        let snapshot =
            || serde_json::from_str::<WorkspaceStrategy>(r#"{"type":"snapshot"}"#).unwrap();
        let reason = |cwd, isolation| match resolve_remote_task_workspace_strategy(
            cwd,
            isolation,
            Some(snapshot()),
            None,
        ) {
            Ok(strategy) => {
                assert_eq!(strategy, Some(snapshot()));
                None
            }
            Err(SurfaceResult::Error { error }) => Some(error.reason),
            Err(other) => panic!("{other:?}"),
        };
        assert_eq!(reason(Some("/srv/app"), None), None);
        assert_eq!(
            reason(Some("/srv/app"), Some(ThreadStartMcpIsolation::Worktree)),
            None
        );
        assert_eq!(
            reason(Some("/srv/app"), Some(ThreadStartMcpIsolation::Shared)).as_deref(),
            Some("invalid_params")
        );
        assert_eq!(
            reason(None, None).as_deref(),
            Some("remote_target_folder_required")
        );
    }

    #[tokio::test]
    async fn infers_origin_and_only_tracks_pushed_origin_branch() {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&repo).unwrap();

        let git = Git::new("git");
        let run = |args: &[&str]| {
            let git = git.clone();
            let repo = repo.clone();
            let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
            async move {
                let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                let out = git
                    .run("test", &repo, &refs, isolated_git_options())
                    .await
                    .unwrap();
                assert!(out.success(), "git {refs:?} failed: {}", out.stderr);
                out.stdout
            }
        };
        run(&["init", "-b", "goat2"]).await;
        run(&["config", "user.email", "test@example.com"]).await;
        run(&["config", "user.name", "Test"]).await;
        std::fs::write(repo.join("README.md"), "hi\n").unwrap();
        run(&["add", "README.md"]).await;
        run(&["commit", "-m", "init"]).await;
        run(&[
            "remote",
            "add",
            "origin",
            "https://tok:secret@github.com/goat-si/goat.git",
        ])
        .await;

        // Without refs/remotes/origin/goat2, tracked_branch is None (safe fallback to default branch)
        let first = infer_caller_remote_repo(&data, &repo).await.unwrap();
        assert_eq!(
            first.repo_url.as_str(),
            "https://github.com/goat-si/goat.git"
        );
        assert_eq!(first.tracked_branch, None);

        // Once refs/remotes/origin/goat2 exists, tracked_branch is Some("goat2")
        let head = run(&["rev-parse", "HEAD"]).await;
        run(&["update-ref", "refs/remotes/origin/goat2", head.trim()]).await;
        let second = infer_caller_remote_repo(&data, &repo).await.unwrap();
        assert_eq!(
            second.repo_url.as_str(),
            "https://github.com/goat-si/goat.git"
        );
        assert_eq!(second.tracked_branch, GitRefName::parse("goat2"));
    }
}
