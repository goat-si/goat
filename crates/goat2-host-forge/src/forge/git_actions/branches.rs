//! Git branch operations: create, checkout and delete with worktree safety, and repository init.

use super::*;

pub(crate) async fn ensure_repo_root(git: &Git, cwd: &Path) -> Result<PathBuf, GitActionError> {
    if !cwd.is_absolute() {
        return Err(GitActionError::InvalidRequest(
            "cwd must be an absolute path.".to_owned(),
        ));
    }
    if !cwd.is_dir() {
        return Err(GitActionError::Precondition(
            "The selected folder is not a Git repository.".to_owned(),
        ));
    }
    let out = git
        .run(
            "git_actions.branch.toplevel",
            cwd,
            &["rev-parse", "--show-toplevel"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if !out.success() {
        if is_non_repository_stderr(&out.stderr) {
            return Err(GitActionError::Precondition(
                "The selected folder is not a Git repository.".to_owned(),
            ));
        }
        return Err(GitActionError::GitFailed(
            "Could not resolve Git repository root.".to_owned(),
        ));
    }
    let raw = out.stdout.trim_end_matches(['\r', '\n']);
    if raw.is_empty() {
        return Err(GitActionError::Precondition(
            "The selected folder is not a Git repository.".to_owned(),
        ));
    }
    Ok(PathBuf::from(raw))
}

pub(super) async fn validate_branch_format(
    git: &Git,
    repo_root: &Path,
    name: &str,
    label: &str,
) -> Result<(), GitActionError> {
    validate_ref_name(name, label)?;
    if name == "HEAD"
        || name == "@"
        || name.starts_with("refs/")
        || name.chars().any(char::is_whitespace)
    {
        return Err(GitActionError::InvalidRequest(format!(
            "Invalid {label} name."
        )));
    }
    let check = git
        .run(
            "git_actions.branch.check_ref_format",
            repo_root,
            &["check-ref-format", "--branch", name],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if !check.success() {
        return Err(GitActionError::InvalidRequest(format!(
            "Invalid {label} name."
        )));
    }
    Ok(())
}

async fn ref_exists(git: &Git, repo_root: &Path, full_ref: &str) -> Result<bool, GitActionError> {
    let out = git
        .run(
            "git_actions.branch.show_ref",
            repo_root,
            &["show-ref", "--verify", "--quiet", full_ref],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    Ok(out.success())
}

async fn resolve_commit_sha(
    git: &Git,
    repo_root: &Path,
    rev: &str,
) -> Result<Option<String>, GitActionError> {
    let target = format!("{rev}^{{commit}}");
    let out = git
        .run(
            "git_actions.branch.rev_parse_commit",
            repo_root,
            &["rev-parse", "--verify", "--quiet", &target],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if !out.success() {
        return Ok(None);
    }
    let sha = out.stdout.trim();
    Ok((!sha.is_empty()).then(|| sha.to_owned()))
}

pub(super) async fn read_current_branch(
    git: &Git,
    repo_root: &Path,
) -> Result<Option<String>, GitActionError> {
    let out = git
        .run(
            "git_actions.branch.current",
            repo_root,
            &["symbolic-ref", "--quiet", "HEAD"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if !out.success() {
        return Ok(None);
    }
    Ok(out
        .stdout
        // Only the line break: ref names may contain non-ASCII whitespace (v1 GitRefName).
        .trim_end_matches(['\n', '\r'])
        .strip_prefix("refs/heads/")
        .filter(|b| !b.is_empty())
        .map(str::to_owned))
}

fn parse_worktree_branch_list(output: &str, separator: char) -> Vec<(PathBuf, String)> {
    let mut entries = Vec::new();
    let (mut path, mut branch, mut prunable) = (None::<PathBuf>, None::<String>, false);
    let mut flush =
        |path: &mut Option<PathBuf>, branch: &mut Option<String>, prunable: &mut bool| {
            if let (Some(p), Some(b), false) = (path.take(), branch.take(), *prunable) {
                entries.push((p, b));
            }
            *prunable = false;
        };
    for field in output.split(separator) {
        let field = field.strip_suffix('\r').unwrap_or(field);
        if field.is_empty() {
            flush(&mut path, &mut branch, &mut prunable);
        } else if let Some(p) = field.strip_prefix("worktree ") {
            path = Some(PathBuf::from(p));
        } else if let Some(b) = field.strip_prefix("branch refs/heads/") {
            branch = Some(b.to_owned());
        } else if field == "prunable" || field.starts_with("prunable ") {
            prunable = true;
        }
    }
    flush(&mut path, &mut branch, &mut prunable);
    entries
}

async fn list_worktree_branches(
    git: &Git,
    repo_root: &Path,
) -> Result<Vec<(PathBuf, String)>, GitActionError> {
    let out_z = git
        .run(
            "git_actions.branch.worktree_list",
            repo_root,
            &["worktree", "list", "--porcelain", "-z"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if out_z.success() {
        return Ok(parse_worktree_branch_list(&out_z.stdout, '\0'));
    }
    let out = git
        .run(
            "git_actions.branch.worktree_list_lines",
            repo_root,
            &["worktree", "list", "--porcelain"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if out.success() {
        return Ok(parse_worktree_branch_list(&out.stdout, '\n'));
    }
    Ok(Vec::new())
}

async fn find_other_worktree_using_branch(
    git: &Git,
    repo_root: &Path,
    branch: &str,
) -> Result<Option<PathBuf>, GitActionError> {
    let canonical_root =
        std::fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    for (wt_path, wt_branch) in list_worktree_branches(git, repo_root).await? {
        if wt_branch != branch {
            continue;
        }
        let wt_canon = std::fs::canonicalize(&wt_path).unwrap_or_else(|_| wt_path.clone());
        if wt_canon != canonical_root {
            return Ok(Some(wt_path));
        }
    }
    Ok(None)
}

async fn resolve_default_branch_for_delete(git: &Git, repo_root: &Path) -> Option<String> {
    if let Ok(Some(remote)) = resolve_primary_remote(git, repo_root).await {
        let remote_head = format!("refs/remotes/{remote}/HEAD");
        if let Ok(sym) = git
            .run(
                "git_actions.branch.primary_remote_head",
                repo_root,
                &["symbolic-ref", "--quiet", &remote_head],
                GitOptions {
                    allow_non_zero_exit: true,
                    env: non_interactive_env(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await
            && sym.success()
            && let Some(branch) = sym
                .stdout
                .trim()
                .strip_prefix(&format!("refs/remotes/{remote}/"))
                .filter(|b| !b.is_empty() && *b != "HEAD")
        {
            return Some(branch.to_owned());
        }
    }
    resolve_default_branch(git, repo_root).await
}

async fn derive_local_branch_from_remote(
    git: &Git,
    repo_root: &Path,
    remote_ref: &str,
) -> Result<Option<String>, GitActionError> {
    let mut remotes = list_remotes(git, repo_root).await?;
    remotes.sort_by_key(|name| std::cmp::Reverse(name.len()));
    for remote in &remotes {
        if let Some(branch) = remote_ref
            .strip_prefix(remote.as_str())
            .and_then(|rest| rest.strip_prefix('/'))
            && !branch.is_empty()
            && branch != "HEAD"
        {
            return Ok(Some(branch.to_owned()));
        }
    }
    if let Some((_, branch)) = remote_ref.split_once('/')
        && !branch.is_empty()
        && branch != "HEAD"
    {
        return Ok(Some(branch.to_owned()));
    }
    Ok(None)
}

fn classify_checkout_stderr(raw_stderr: &str, branch: &str) -> GitActionError {
    let redacted = crate::worktree::redact::redact_log_text(raw_stderr).to_ascii_lowercase();
    if redacted.contains("already checked out at") || redacted.contains("already used by worktree")
    {
        return GitActionError::Precondition(format!(
            "Branch '{branch}' is already checked out in another worktree."
        ));
    }
    if redacted.contains("would be overwritten by checkout")
        || redacted.contains("would be overwritten by switch")
        || redacted.contains("local changes")
        || redacted.contains("please commit your changes or stash them")
        || redacted.contains("untracked working tree files")
    {
        return GitActionError::Precondition(
            "Cannot switch branches because local working tree changes would be overwritten. Commit or stash your changes first."
                .to_owned(),
        );
    }
    GitActionError::GitFailed(format!("Failed to check out branch '{branch}'."))
}

/// Create a local Git branch from an optional start point (default `HEAD`), optionally checking it
/// out (v1 `vcs.createRef`).
pub async fn create_branch(
    git: &Git,
    input: CreateBranchInput,
) -> Result<GitCreateBranchResult, GitActionError> {
    let repo_root = ensure_repo_root(git, &input.cwd).await?;
    validate_branch_format(git, &repo_root, &input.branch, "branch").await?;
    if ref_exists(git, &repo_root, &format!("refs/heads/{}", input.branch)).await? {
        return Err(GitActionError::Precondition(format!(
            "Branch '{}' already exists.",
            input.branch
        )));
    }

    if let Some(ref start_point) = input.start_point {
        validate_ref_name(start_point, "start point")?;
        if start_point.chars().any(char::is_whitespace) {
            return Err(GitActionError::InvalidRequest(
                "Invalid start point name.".to_owned(),
            ));
        }
        if resolve_commit_sha(git, &repo_root, start_point)
            .await?
            .is_none()
        {
            return Err(GitActionError::NotFound(format!(
                "Start point '{start_point}' not found."
            )));
        }
    } else if resolve_commit_sha(git, &repo_root, "HEAD").await?.is_none() {
        return Err(GitActionError::Precondition(
            "Cannot create a branch before the repository has an initial commit.".to_owned(),
        ));
    }

    if input.checkout {
        let mut args = vec!["checkout", "-b", input.branch.as_str()];
        if let Some(ref sp) = input.start_point {
            args.push(sp.as_str());
        }
        let out = git
            .run(
                "git_actions.branch.create_checkout",
                &repo_root,
                &args,
                GitOptions {
                    allow_non_zero_exit: true,
                    env: non_interactive_env(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await
            .map_err(map_git_error)?;
        if !out.success() {
            return Err(classify_checkout_stderr(&out.stderr, &input.branch));
        }
    } else {
        let mut args = vec!["branch", "--", input.branch.as_str()];
        if let Some(ref sp) = input.start_point {
            args.push(sp.as_str());
        }
        let out = git
            .run(
                "git_actions.branch.create",
                &repo_root,
                &args,
                GitOptions {
                    allow_non_zero_exit: true,
                    env: non_interactive_env(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await
            .map_err(map_git_error)?;
        if !out.success() {
            return Err(GitActionError::GitFailed(format!(
                "Failed to create branch '{}'.",
                input.branch
            )));
        }
    }

    let commit_sha = resolve_commit_sha(git, &repo_root, &format!("refs/heads/{}", input.branch))
        .await?
        .ok_or_else(|| {
            GitActionError::GitFailed(format!(
                "Branch '{}' was created, but its commit could not be resolved.",
                input.branch
            ))
        })?;
    Ok(GitCreateBranchResult {
        branch: input.branch,
        checked_out: input.checkout,
        commit_sha,
    })
}

/// Switch to an existing local branch or materialize and track a remote-tracking branch
/// (v1 `vcs.switchRef`), refusing worktree conflicts and dirty-tree overwrites cleanly.
pub async fn checkout_branch(
    git: &Git,
    input: CheckoutBranchInput,
) -> Result<GitCheckoutBranchResult, GitActionError> {
    let repo_root = ensure_repo_root(git, &input.cwd).await?;
    validate_branch_format(git, &repo_root, &input.branch, "branch").await?;

    let target_local =
        if ref_exists(git, &repo_root, &format!("refs/heads/{}", input.branch)).await? {
            if let Some(other) =
                find_other_worktree_using_branch(git, &repo_root, &input.branch).await?
            {
                return Err(GitActionError::Precondition(format!(
                    "Branch '{}' is already checked out in another worktree ({}).",
                    input.branch,
                    other.display()
                )));
            }
            let out = git
                .run(
                    "git_actions.branch.switch_local",
                    &repo_root,
                    &["switch", input.branch.as_str()],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)?;
            if !out.success() {
                return Err(classify_checkout_stderr(&out.stderr, &input.branch));
            }
            input.branch
        } else if ref_exists(git, &repo_root, &format!("refs/remotes/{}", input.branch)).await? {
            let local_branch = derive_local_branch_from_remote(git, &repo_root, &input.branch)
                .await?
                .ok_or_else(|| {
                    GitActionError::InvalidRequest("Invalid remote branch name.".to_owned())
                })?;
            validate_branch_format(git, &repo_root, &local_branch, "branch").await?;
            if let Some(other) =
                find_other_worktree_using_branch(git, &repo_root, &local_branch).await?
            {
                return Err(GitActionError::Precondition(format!(
                    "Branch '{local_branch}' is already checked out in another worktree ({}).",
                    other.display()
                )));
            }
            let out = if ref_exists(git, &repo_root, &format!("refs/heads/{local_branch}")).await? {
                git.run(
                    "git_actions.branch.switch_existing_local",
                    &repo_root,
                    &["switch", local_branch.as_str()],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)?
            } else {
                let remote_full = format!("refs/remotes/{}", input.branch);
                git.run(
                    "git_actions.branch.checkout_track",
                    &repo_root,
                    &[
                        "checkout",
                        "--track",
                        "-b",
                        local_branch.as_str(),
                        remote_full.as_str(),
                    ],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)?
            };
            if !out.success() {
                return Err(classify_checkout_stderr(&out.stderr, &local_branch));
            }
            local_branch
        } else {
            return Err(GitActionError::NotFound(format!(
                "Branch '{}' does not exist.",
                input.branch
            )));
        };

    let upstream_out = git
        .run(
            "git_actions.branch.upstream",
            &repo_root,
            &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    let upstream_ref = upstream_out
        .success()
        .then(|| upstream_out.stdout.trim().to_owned())
        .filter(|s| !s.is_empty());
    let commit_sha = resolve_commit_sha(git, &repo_root, "HEAD")
        .await?
        .ok_or_else(|| {
            GitActionError::GitFailed(format!(
                "Switched to branch '{target_local}', but HEAD commit could not be resolved."
            ))
        })?;
    Ok(GitCheckoutBranchResult {
        branch: target_local,
        upstream_ref,
        commit_sha,
    })
}

/// Initialize Git in the requested folder, matching v1 `GitVcsDriver.init`.
/// Runs git init in cwd (GOAT 1 GitVcsDriver.ts:823-827: 10 s, 64 KiB). hold stays alive until
/// git has exited, also when the caller is cancelled, so the repository locks it carries never let a
/// second write overlap a dying git init.
pub async fn init_repository(
    git: &Git,
    cwd: &Path,
    hold: Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>,
) -> Result<GitInitResult, GitActionError> {
    git.run(
        "git_actions.init",
        cwd,
        &["init"],
        GitOptions {
            env: non_interactive_env(),
            timeout: Some(Duration::from_secs(10)),
            max_stdout: Some(64 * 1024),
            max_stderr: Some(64 * 1024),
            hold_until_exit: hold,
            ..Default::default()
        },
    )
    .await
    .map_err(map_git_error)?;
    Ok(GitInitResult {
        cwd: cwd.to_string_lossy().into_owned(),
    })
}

/// Delete a local Git branch (`-d` by default, `-D` when `force == true`), refusing current,
/// default, and worktree-checked-out branches.
pub async fn delete_branch(
    git: &Git,
    input: DeleteBranchInput,
) -> Result<GitDeleteBranchResult, GitActionError> {
    let repo_root = ensure_repo_root(git, &input.cwd).await?;
    validate_branch_format(git, &repo_root, &input.branch, "branch").await?;

    let deleted_sha = resolve_commit_sha(git, &repo_root, &format!("refs/heads/{}", input.branch))
        .await?
        .ok_or_else(|| {
            GitActionError::NotFound(format!("Branch '{}' does not exist.", input.branch))
        })?;

    if read_current_branch(git, &repo_root).await?.as_deref() == Some(input.branch.as_str()) {
        return Err(GitActionError::Precondition(format!(
            "Cannot delete the currently checked-out branch '{}'.",
            input.branch
        )));
    }
    if let Some(other) = find_other_worktree_using_branch(git, &repo_root, &input.branch).await? {
        return Err(GitActionError::Precondition(format!(
            "Cannot delete branch '{}' because it is checked out in another worktree ({}).",
            input.branch,
            other.display()
        )));
    }
    if resolve_default_branch_for_delete(git, &repo_root)
        .await
        .as_deref()
        == Some(input.branch.as_str())
    {
        return Err(GitActionError::Precondition(format!(
            "Cannot delete the repository's default branch '{}'.",
            input.branch
        )));
    }

    let flag = if input.force { "-D" } else { "-d" };
    let out = git
        .run(
            "git_actions.branch.delete",
            &repo_root,
            &["branch", flag, "--", input.branch.as_str()],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if !out.success() {
        let redacted = crate::worktree::redact::redact_log_text(&out.stderr).to_ascii_lowercase();
        if !input.force && redacted.contains("not fully merged") {
            return Err(GitActionError::Precondition(format!(
                "Branch '{}' is not fully merged. Pass force: true to delete it anyway.",
                input.branch
            )));
        }
        if redacted.contains("used by worktree") || redacted.contains("checked out at") {
            return Err(GitActionError::Precondition(format!(
                "Cannot delete branch '{}' because it is checked out in another worktree.",
                input.branch
            )));
        }
        if redacted.contains("not found") {
            return Err(GitActionError::NotFound(format!(
                "Branch '{}' does not exist.",
                input.branch
            )));
        }
        return Err(GitActionError::GitFailed(format!(
            "Failed to delete branch '{}'.",
            input.branch
        )));
    }

    Ok(GitDeleteBranchResult {
        branch: input.branch,
        forced: input.force,
        deleted_sha,
    })
}
