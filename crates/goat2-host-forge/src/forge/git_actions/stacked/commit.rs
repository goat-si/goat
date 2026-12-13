//! Commit step of a stacked action: selected-path staging and the commit itself.

use super::*;

pub(super) async fn run_commit_step(
    ctx: &StackedContext<'_>,
    input: &StackedActionInput,
    parsed_commit_message: Option<(String, String)>,
    steps: &mut StackedSteps,
) -> Result<(), GitActionFailure> {
    let StackedContext { git, repo_root, .. } = *ctx;
    let current = match read_git_status(git, repo_root).await {
        Ok(s) => s,
        Err(err) => {
            return Err(steps.fail(err));
        }
    };
    if !current.has_working_tree_changes {
        steps.commit_step = GitCommitStep {
            status: GitCommitStepStatus::SkippedNoChanges,
            commit_sha: None,
            subject: None,
        };
    } else {
        let (subject, body) = match parsed_commit_message {
            Some(parsed) => parsed,
            None => {
                let raw = input.commit_message.as_deref().unwrap_or("");
                match parse_commit_message(raw) {
                    Ok(p) => p,
                    Err(err) => {
                        return Err(steps.fail(err));
                    }
                }
            }
        };
        steps.mutated = true;
        progress::emit(GitActionProgressEvent::PhaseStarted {
            phase: GitActionProgressPhase::Commit,
            label: "Committing...".to_owned(),
        });
        // v1 @ 064e2b2814d GitVcsDriverCore.ts:1893-1903: a conflicted path outside the selection
        // keeps the index as it is (reset would drop its conflict stages) and the commit takes
        // only the selected paths (`commit --only`, :2041-2056).
        let mut keep_unselected_conflicts = false;
        if let Some(paths) = &input.file_paths {
            // Isolate selected paths from pre-staged index entries (v1 GitVcsDriverCore.ts:2412-2420).
            keep_unselected_conflicts =
                match partial_commit::has_unselected_conflicts(git, repo_root, paths).await {
                    Ok(keep) => keep,
                    Err(err) => {
                        return Err(steps.fail(err));
                    }
                };
            let staged = if keep_unselected_conflicts {
                stage_paths(git, repo_root, paths, &[], non_interactive_env()).await
            } else {
                replace_index_with_selection(git, repo_root, paths).await
            };
            if let Err(err) = staged {
                return Err(steps.fail(err));
            }
        } else if let Err(err) = git
            .run(
                "git_actions.stage_all",
                repo_root,
                &["add", "-A"],
                GitOptions {
                    env: non_interactive_env(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await
            .map_err(map_git_error)
        {
            return Err(steps.fail(err));
        }

        let staged = match git
            .run(
                "git_actions.check_staged",
                repo_root,
                &["diff", "--cached", "--quiet"],
                GitOptions {
                    allow_non_zero_exit: true,
                    env: non_interactive_env(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await
            .map_err(map_git_error)
        {
            Ok(out) => out,
            Err(err) => {
                return Err(steps.fail(err));
            }
        };
        if staged.exit_code == Some(0) {
            steps.commit_step = GitCommitStep {
                status: GitCommitStepStatus::SkippedNoChanges,
                commit_sha: None,
                subject: None,
            };
        } else {
            let mut commit_args = vec!["commit", "-m", subject.as_str()];
            if !body.is_empty() {
                commit_args.push("-m");
                commit_args.push(body.as_str());
            }
            // v1 GitVcsDriverCore.ts:2041-2056: `--only` with NUL-delimited literal pathspecs.
            let only_paths = input
                .file_paths
                .as_ref()
                .filter(|_| keep_unselected_conflicts)
                .map(|paths| paths.join("\0"));
            if only_paths.is_some() {
                commit_args.insert(0, "--literal-pathspecs");
                commit_args.extend(["--only", "--pathspec-from-file=-", "--pathspec-file-nul"]);
            }
            if let Err(err) = trace2::run_git_with_hook_progress(
                git,
                "git_actions.commit",
                repo_root,
                &commit_args,
                GitOptions {
                    env: non_interactive_env(),
                    stdin: only_paths,
                    timeout: Some(COMMIT_TIMEOUT),
                    ..Default::default()
                },
                true,
            )
            .await
            .map_err(map_git_error)
            {
                return Err(steps.fail(err));
            }
            let sha = match git
                .stdout(
                    "git_actions.rev_parse_head",
                    repo_root,
                    &["rev-parse", "HEAD"],
                )
                .await
                .map_err(map_git_error)
            {
                Ok(sha) => sha,
                Err(err) => {
                    return Err(steps.fail(err));
                }
            };
            steps.commit_step = GitCommitStep {
                status: GitCommitStepStatus::Created,
                commit_sha: Some(sha),
                subject: Some(subject),
            };
        }
    }
    Ok(())
}

async fn replace_index_with_selection(
    git: &Git,
    repo_root: &Path,
    paths: &[String],
) -> Result<(), GitActionError> {
    let index_path = git
        .stdout(
            "git_actions.selected_index_path",
            repo_root,
            &["rev-parse", "--git-path", "index"],
        )
        .await
        .map_err(map_git_error)?;
    let prepare_error =
        || GitActionError::GitFailed("Could not prepare the selected Git files.".into());
    let index = resolve_index_path(repo_root.join(index_path.trim())).ok_or_else(prepare_error)?;
    let mut lock_name = index.file_name().ok_or_else(prepare_error)?.to_os_string();
    lock_name.push(".lock");
    // Hold Git's normal index lock across the snapshot and publish. Another Git client
    // can neither stage a competing index nor check out a different worktree under us.
    let lock = tempfile::Builder::new()
        .prefix(&lock_name)
        .rand_bytes(0)
        .tempfile_in(index.parent().ok_or_else(prepare_error)?)
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::AlreadyExists {
                GitActionError::Precondition("Git index is locked.".into())
            } else {
                prepare_error()
            }
        })?
        .into_temp_path();
    let has_head = git
        .run(
            "git_actions.has_head",
            repo_root,
            &["rev-parse", "--verify", "--quiet", "HEAD"],
            GitOptions {
                allow_non_zero_exit: true,
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?
        .success();

    // Start from a copy to preserve sparse and stat flags. Reset by path so
    // preparation only changes the private index, even when staging fails.
    let tmp = tempfile::tempdir().map_err(|_| prepare_error())?;
    let private_index = tmp.path().join("index");
    let mut env = non_interactive_env();
    env.push((
        "GIT_INDEX_FILE".to_owned(),
        private_index.to_string_lossy().into_owned(),
    ));
    let options = || GitOptions {
        env: env.clone(),
        timeout: Some(QUICK_TIMEOUT),
        ..Default::default()
    };
    match text_context::copy_index(&index, &private_index) {
        Ok(()) => {
            git.run(
                "git_actions.detach_selected_split_index",
                repo_root,
                &[
                    "-c",
                    "core.splitIndex=false",
                    "-c",
                    "splitIndex.sharedIndexExpire=never",
                    "update-index",
                    "--no-split-index",
                ],
                options(),
            )
            .await
            .map_err(map_git_error)?;
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(prepare_error()),
    }
    git.run(
        "git_actions.reset_index_for_selected",
        repo_root,
        if has_head {
            &[
                "-c",
                "core.splitIndex=false",
                "reset",
                "--quiet",
                "HEAD",
                "--",
                ":/",
            ]
        } else {
            &["-c", "core.splitIndex=false", "read-tree", "--empty"]
        },
        options(),
    )
    .await
    .map_err(map_git_error)?;
    stage_paths(git, repo_root, paths, &["-c", "core.splitIndex=false"], env).await?;
    text_context::copy_index(&private_index, &lock).map_err(|_| prepare_error())?;
    lock.persist(&index).map_err(|_| prepare_error())?;
    Ok(())
}

fn resolve_index_path(mut index: PathBuf) -> Option<PathBuf> {
    // Git's lockfile.c follows up to five index symlinks before adding ".lock".
    for _ in 0..5 {
        let Ok(target) = std::fs::read_link(&index) else {
            return Some(index);
        };
        index = index.parent()?.join(target);
    }
    std::fs::read_link(&index).is_err().then_some(index)
}

async fn stage_paths(
    git: &Git,
    repo_root: &Path,
    paths: &[String],
    config: &[&str],
    env: Vec<(String, String)>,
) -> Result<(), GitActionError> {
    let mut args = config.to_vec();
    args.extend([
        "--literal-pathspecs",
        "add",
        "-A",
        "--pathspec-from-file=-",
        "--pathspec-file-nul",
    ]);
    git.run(
        "git_actions.stage_paths",
        repo_root,
        &args,
        GitOptions {
            env,
            stdin: Some(paths.join("\0")),
            timeout: Some(QUICK_TIMEOUT),
            ..Default::default()
        },
    )
    .await
    .map_err(map_git_error)?;
    Ok(())
}
