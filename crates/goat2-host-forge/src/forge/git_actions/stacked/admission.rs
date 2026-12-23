//! Admission for a stacked action: every precondition is checked, and every suggestion and
//! remote target resolved, before the first repository mutation.

use super::*;

pub(super) async fn admit(
    git: &Git,
    pr_driver: &dyn ForgePrDriver,
    text: Option<&dyn text_generation::GitTextGenerator>,
    input: &mut StackedActionInput,
    options: &GitTextOptions,
    started: &mut ActionStart,
) -> Result<StackedPlan, GitActionFailure> {
    let cwd = &input.cwd;
    if !cwd.is_absolute() {
        return Err(GitActionFailure::pre_mutation(
            GitActionError::InvalidRequest("cwd must be an absolute path.".to_owned()),
        ));
    }

    let initial = read_git_status(git, cwd)
        .await
        .map_err(GitActionFailure::pre_mutation)?;
    if !initial.is_repo {
        return Err(GitActionFailure::pre_mutation(
            GitActionError::Precondition("The selected folder is not a Git repository.".to_owned()),
        ));
    }
    let repo_root = resolve_repo_root(git, cwd)
        .await
        .map_err(GitActionFailure::pre_mutation)?;

    let wants_commit = matches!(
        input.action,
        GitStackedAction::Commit | GitStackedAction::CommitPush | GitStackedAction::CommitPushPr
    );
    // GitManager.ts:2793-2813 @ 064e2b2814d: always check the destination for
    // CreatePr, because a locally current upstream may have changed remotely.
    let wants_push = matches!(
        input.action,
        GitStackedAction::Push
            | GitStackedAction::CommitPush
            | GitStackedAction::CommitPushPr
            | GitStackedAction::CreatePr
    );
    let wants_pr = matches!(
        input.action,
        GitStackedAction::CreatePr | GitStackedAction::CommitPushPr
    );

    // -------------------- Pre-mutation validation (zero repo side effects) --------------------
    // v1 GitManager.ts:2974-2980
    if input.feature_branch && !wants_commit {
        return Err(GitActionFailure::pre_mutation(
            GitActionError::InvalidRequest(
                "Feature-branch checkout is only supported for commit actions.".to_owned(),
            ),
        ));
    }
    // v1 GitManager.ts:2993-3006
    if !input.feature_branch && wants_push && initial.ref_name.is_none() {
        return Err(GitActionFailure::pre_mutation(
            GitActionError::Precondition("Cannot push from detached HEAD.".to_owned()),
        ));
    }
    if !input.feature_branch && wants_pr && initial.ref_name.is_none() {
        return Err(GitActionFailure::pre_mutation(
            GitActionError::Precondition(
                "Cannot create a pull request from detached HEAD.".to_owned(),
            ),
        ));
    }

    if let Some(paths) = &input.file_paths {
        if paths.is_empty() {
            return Err(GitActionFailure::pre_mutation(
                GitActionError::InvalidRequest(
                    "filePaths must be non-empty when provided.".to_owned(),
                ),
            ));
        }
        for path in paths {
            validate_file_path(path).map_err(GitActionFailure::pre_mutation)?;
        }
    }
    if let Some(base) = &input.pr_base_branch {
        validate_ref_name(base, "base branch").map_err(GitActionFailure::pre_mutation)?;
    }

    // v1 GitManager.ts:1770-1823,2746-2781 @ 064e2b2814d: resolve one suggestion
    // before checkout, and derive a branch from a custom subject without a provider.
    let needs_branch = input.feature_branch
        && input
            .branch_name
            .as_deref()
            .is_none_or(|s| s.trim().is_empty());
    let needs_message = input
        .commit_message
        .as_deref()
        .is_none_or(|s| s.trim().is_empty());
    let mut branch_phase_announced = false;
    let mut skip_selected_commit = false;
    if wants_commit
        && initial.has_working_tree_changes
        && (needs_branch || (needs_message && text.is_some()))
    {
        if input.file_paths.is_some() {
            check_no_partial_commit_conflict_state(git, &repo_root)
                .await
                .map_err(GitActionFailure::pre_mutation)?;
        }
        let mut preferred = None;
        if needs_message {
            if let Some(generator) = text {
                started.ensure();
                if input.feature_branch {
                    branch_phase_announced = true;
                    progress::emit(GitActionProgressEvent::PhaseStarted {
                        phase: GitActionProgressPhase::Branch,
                        label: "Preparing feature branch...".to_owned(),
                    });
                } else {
                    progress::emit(GitActionProgressEvent::PhaseStarted {
                        phase: GitActionProgressPhase::Commit,
                        label: "Generating commit message...".to_owned(),
                    });
                }
                let context = text_context::prepare_commit_context(
                    git,
                    &repo_root,
                    input.file_paths.as_deref(),
                )
                .await
                .map_err(GitActionFailure::pre_mutation)?;
                if let Some(context) = context {
                    let examples = if options.style
                        == goat2_contracts::SourceControlWritingStyle::RepoConventions
                    {
                        text_context::read_style_examples_for_writer(
                            git,
                            &repo_root,
                            options.claude_writer,
                        )
                        .await
                    } else {
                        String::new()
                    };
                    let suggestion = text_generation::generate_commit(
                        generator,
                        &repo_root,
                        initial.ref_name.as_deref(),
                        &context.summary,
                        &context.patch,
                        needs_branch,
                        &text_generation::writing_policy(options, false, &examples),
                    )
                    .await
                    .map_err(GitActionFailure::pre_mutation)?;
                    preferred = suggestion.branch;
                    input.commit_message = Some(text_generation::format_commit_message(
                        &suggestion.subject,
                        &suggestion.body,
                    ));
                } else if input.feature_branch {
                    return Err(GitActionFailure::pre_mutation(
                        GitActionError::Precondition("No selected changes to commit.".into()),
                    ));
                } else {
                    // v1 GitManager.ts:1854-1863: no selected changes skips the commit.
                    skip_selected_commit = true;
                }
            }
        } else if needs_branch {
            text_context::prepare_commit_context(git, &repo_root, input.file_paths.as_deref())
                .await
                .map_err(GitActionFailure::pre_mutation)?
                .ok_or_else(|| {
                    GitActionFailure::pre_mutation(GitActionError::Precondition(
                        "No selected changes to commit.".into(),
                    ))
                })?;
            let (subject, _) =
                parse_commit_message(input.commit_message.as_deref().unwrap_or_default())
                    .map_err(GitActionFailure::pre_mutation)?;
            preferred = Some(text_generation::sanitize_feature_branch_name(&subject));
        }
        if needs_branch && let Some(preferred) = preferred {
            let output = git
                .run(
                    "git_actions.local_branches",
                    &repo_root,
                    &["for-each-ref", "--format=%(refname:strip=2)", "refs/heads/"],
                    GitOptions {
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)
                .map_err(GitActionFailure::pre_mutation)?;
            crate::worktree::git::complete("git_actions.local_branches", &repo_root, &output)
                .map_err(map_git_error)
                .map_err(GitActionFailure::pre_mutation)?;
            let existing = output.stdout.lines().map(str::to_owned).collect::<Vec<_>>();
            input.branch_name = Some(text_generation::resolve_auto_feature_branch_name(
                &existing, &preferred,
            ));
        }
    }

    // Validate feature-branch preconditions before mutating.
    let validated_feature_branch = if input.feature_branch {
        if !initial.has_working_tree_changes {
            return Err(GitActionFailure::pre_mutation(
                GitActionError::Precondition(
                    "No working tree changes to commit on a new feature branch.".to_owned(),
                ),
            ));
        }
        let name = input
            .branch_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                GitActionFailure::pre_mutation(GitActionError::InvalidRequest(
                    "branchName is required when featureBranch is true.".to_owned(),
                ))
            })?;
        validate_ref_name(name, "branch").map_err(GitActionFailure::pre_mutation)?;
        let check = git
            .run(
                "git_actions.check_ref_format",
                &repo_root,
                &["check-ref-format", "--branch", name],
                GitOptions {
                    allow_non_zero_exit: true,
                    env: non_interactive_env(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await
            .map_err(map_git_error)
            .map_err(GitActionFailure::pre_mutation)?;
        if !check.success() {
            return Err(GitActionFailure::pre_mutation(
                GitActionError::InvalidRequest("Invalid Git branch name.".to_owned()),
            ));
        }
        let exists = git
            .run(
                "git_actions.check_branch_exists",
                &repo_root,
                &[
                    "show-ref",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{name}"),
                ],
                GitOptions {
                    allow_non_zero_exit: true,
                    env: non_interactive_env(),
                    timeout: Some(QUICK_TIMEOUT),
                    ..Default::default()
                },
            )
            .await
            .map_err(map_git_error)
            .map_err(GitActionFailure::pre_mutation)?;
        if exists.success() {
            return Err(GitActionFailure::pre_mutation(
                GitActionError::Precondition(format!("Branch '{name}' already exists.")),
            ));
        }
        Some(name.to_owned())
    } else {
        None
    };

    // Validate commit message & selective-staging merge/cherry-pick/revert state BEFORE mutating.
    let parsed_commit_message =
        if wants_commit && initial.has_working_tree_changes && !skip_selected_commit {
            let raw_msg = input.commit_message.as_deref().ok_or_else(|| {
                GitActionFailure::pre_mutation(GitActionError::InvalidRequest(
                    "commitMessage is required when committing working tree changes.".to_owned(),
                ))
            })?;
            let parsed = parse_commit_message(raw_msg).map_err(GitActionFailure::pre_mutation)?;
            if input.file_paths.is_some() {
                check_no_partial_commit_conflict_state(git, &repo_root)
                    .await
                    .map_err(GitActionFailure::pre_mutation)?;
            }
            Some(parsed)
        } else {
            None
        };

    // Validate remote availability before mutating when a push will be required.
    if wants_push && (!initial.has_upstream || input.feature_branch) {
        let remote = resolve_primary_remote(git, &repo_root)
            .await
            .map_err(GitActionFailure::pre_mutation)?;
        if remote.is_none() {
            return Err(GitActionFailure::pre_mutation(
                GitActionError::Precondition(
                    "Cannot push because no git remote is configured for this repository."
                        .to_owned(),
                ),
            ));
        }
    }

    // Validate PR target branch (`ensurePrHeadIsNotBase`) & forge readiness BEFORE mutating.
    let resolved_pr_base = if wants_pr {
        let target_head = validated_feature_branch
            .as_deref()
            .or(initial.ref_name.as_deref())
            .ok_or_else(|| {
                GitActionFailure::pre_mutation(GitActionError::Precondition(
                    "Cannot create a pull request from detached HEAD.".to_owned(),
                ))
            })?;
        let target = if input.pr_target_parent {
            Some(input.validated_fork_target.as_ref().ok_or_else(|| {
                GitActionFailure::pre_mutation(GitActionError::Precondition(
                    "The fork parent was not verified.".into(),
                ))
            })?)
        } else {
            None
        };
        let remote = if let Some(target) = target {
            validate_fork_destination(
                git,
                &repo_root,
                target,
                target_head,
                !input.feature_branch && initial.has_upstream,
            )
            .await
            .map_err(GitActionFailure::pre_mutation)?;
            target.remote.clone()
        } else {
            resolve_primary_remote(git, &repo_root)
                .await
                .map_err(GitActionFailure::pre_mutation)?
                .ok_or_else(|| {
                    GitActionFailure::pre_mutation(GitActionError::Precondition(
                        "Cannot create a pull request without a git remote.".into(),
                    ))
                })?
        };
        let base_branch = match &input.pr_base_branch {
            Some(base) => base.clone(),
            None if target.is_some() => resolve_remote_default_branch(git, &repo_root, &remote)
                .await
                .map_err(GitActionFailure::pre_mutation)?,
            None => resolve_default_branch(git, &repo_root)
                .await
                .unwrap_or_else(|| "main".to_owned()),
        };
        validate_ref_name(&base_branch, "base branch").map_err(GitActionFailure::pre_mutation)?;
        if target_head == base_branch && target.is_none() {
            return Err(GitActionFailure::pre_mutation(GitActionError::Precondition("Cannot create a pull request when the head branch is the same as the base branch.".into())));
        }
        if input.pr_base_branch.is_some() || target.is_some() {
            let remote_ref = format!("refs/remotes/{remote}/{base_branch}");
            let result = git
                .run(
                    "git_actions.validate_pr_base_ref",
                    &repo_root,
                    &["show-ref", "--verify", "--quiet", &remote_ref],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error)
                .map_err(GitActionFailure::pre_mutation)?;
            if !result.success() {
                return Err(GitActionFailure::pre_mutation(GitActionError::Precondition("The selected base branch does not exist on the remote. Fetch the remote and try again.".into())));
            }
        }
        pr_driver
            .check_ready_for_base(&repo_root, &remote)
            .await
            .map_err(GitActionFailure::pre_mutation)?;
        Some((base_branch, remote))
    } else {
        None
    };

    let selected_pr_template = if let Some(path) = input.pr_template_path.as_deref() {
        if !wants_pr {
            return Err(GitActionFailure::pre_mutation(
                GitActionError::InvalidRequest(
                    "A pull request template can only be selected for a create action.".into(),
                ),
            ));
        }
        let choices = if input.pr_target_parent {
            let (base, remote) = resolved_pr_base.as_ref().ok_or_else(|| {
                GitActionFailure::pre_mutation(GitActionError::Precondition(
                    "The pull request base branch could not be resolved.".into(),
                ))
            })?;
            read_pr_template_choices_with_remote(git, &repo_root, Some(base), Some(remote)).await
        } else {
            read_pr_template_choices(git, &repo_root, input.pr_base_branch.as_deref()).await
        }
        .map_err(GitActionFailure::pre_mutation)?;
        Some(
            choices
                .into_iter()
                .find(|[name, _]| name == path)
                .map(|[_, body]| body)
                .ok_or_else(|| {
                    GitActionFailure::pre_mutation(GitActionError::InvalidRequest(
                        "The selected pull request template is not available in the base branch."
                            .into(),
                    ))
                })?,
        )
    } else {
        None
    };

    // Template discovery and text preparation are reads, but can take long enough for another
    // process to change a remote after the first admission check. Fence the first mutation too.
    if wants_pr && input.pr_target_parent {
        let target = input.validated_fork_target.as_ref().ok_or_else(|| {
            GitActionFailure::pre_mutation(GitActionError::Precondition(
                "The fork's parent repository was not verified.".into(),
            ))
        })?;
        let head = validated_feature_branch
            .as_deref()
            .or(initial.ref_name.as_deref())
            .ok_or_else(|| {
                GitActionFailure::pre_mutation(GitActionError::Precondition(
                    "Cannot create a pull request from detached HEAD.".into(),
                ))
            })?;
        validate_fork_destination(
            git,
            &repo_root,
            target,
            head,
            !input.feature_branch && initial.has_upstream,
        )
        .await
        .map_err(GitActionFailure::pre_mutation)?;
    }

    Ok(StackedPlan {
        repo_root,
        wants_commit,
        wants_push,
        wants_pr,
        branch_phase_announced,
        skip_selected_commit,
        validated_feature_branch,
        parsed_commit_message,
        resolved_pr_base,
        selected_pr_template,
    })
}
