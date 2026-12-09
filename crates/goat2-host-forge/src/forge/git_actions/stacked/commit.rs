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
                .map_err(map_git_error)
                .map(|o| o.success());
            let has_head = match has_head {
                Ok(v) => v,
                Err(err) => {
                    return Err(steps.fail(err));
                }
            };
            let reset_args: &[&str] = if has_head {
                &["reset", "--quiet"]
            } else {
                &["read-tree", "--empty"]
            };
            if !keep_unselected_conflicts
                && let Err(err) = git
                    .run(
                        "git_actions.reset_index_for_selected",
                        repo_root,
                        reset_args,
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
            // Literal repo-top pathspecs over NUL-delimited stdin: zero pathspec magic evaluation.
            let nul_paths = paths.join("\0");
            if let Err(err) = git
                .run(
                    "git_actions.stage_paths",
                    repo_root,
                    &[
                        "--literal-pathspecs",
                        "add",
                        "-A",
                        "--pathspec-from-file=-",
                        "--pathspec-file-nul",
                    ],
                    GitOptions {
                        env: non_interactive_env(),
                        stdin: Some(nul_paths),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)
            {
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
