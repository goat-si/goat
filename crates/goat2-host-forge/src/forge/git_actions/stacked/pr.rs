//! Pull request step of a stacked action: open the existing PR or write and create a new one.

use super::*;

pub(super) async fn run_pr_step(
    ctx: &StackedContext<'_>,
    input: StackedActionInput,
    resolved_pr_base: Option<(String, String)>,
    pushed_head: Option<(String, String)>,
    selected_pr_template: Option<String>,
    steps: &mut StackedSteps,
) -> Result<(), GitActionFailure> {
    let StackedContext {
        git,
        pr_driver,
        text,
        options,
        repo_root,
    } = *ctx;
    progress::emit(GitActionProgressEvent::PhaseStarted {
        phase: GitActionProgressPhase::Pr,
        label: "Preparing PR...".to_owned(),
    });
    let details = match read_git_status(git, repo_root).await {
        Ok(d) => d,
        Err(err) => {
            return Err(steps.fail(err));
        }
    };
    let branch = match details.ref_name.or_else(|| steps.branch_step.name.clone()) {
        Some(b) => b,
        None => {
            return Err(steps.fail(GitActionError::Precondition(
                "Cannot create a pull request from detached HEAD.".to_owned(),
            )));
        }
    };
    if let Err(err) = validate_ref_name(&branch, "branch") {
        return Err(steps.fail(err));
    }
    if !(details.has_upstream
        || input.validated_fork_target.is_some()
            && steps.push_step.status == GitPushStepStatus::Pushed)
    {
        return Err(steps.fail(GitActionError::Precondition(
            "Current branch has not been pushed. Push before creating a PR.".to_owned(),
        )));
    }

    let Some((base_branch, base_remote)) = resolved_pr_base else {
        return Err(steps.fail(GitActionError::Precondition(
            "The pull request base branch could not be resolved.".to_owned(),
        )));
    };
    let Some((head_remote, head_branch)) = pushed_head else {
        return Err(steps.fail(GitActionError::Precondition(
            "Current branch has not been pushed. Push before creating a PR.".to_owned(),
        )));
    };
    if let Some(target) = input.validated_fork_target.as_ref()
        && let Err(err) = validate_fork_create(git, repo_root, target, &head_remote).await
    {
        return Err(steps.fail(err));
    }
    let existing = match pr_driver
        .find_open_pr_for_base(
            repo_root,
            &head_branch,
            &base_branch,
            &base_remote,
            &head_remote,
        )
        .await
    {
        Ok(v) => v,
        Err(err) => {
            steps.pr_step.status = GitPrStepStatus::Unknown("failed".to_owned());
            return Err(steps.fail(err));
        }
    };
    if let Some(existing) = existing {
        if input.validated_fork_target.as_ref().is_some_and(|target| {
            !format!("{}/{}", existing.host, existing.repository)
                .eq_ignore_ascii_case(&target.parent)
        }) {
            return Err(steps.fail(GitActionError::Precondition(
                "The existing pull request is not in the verified parent repository.".into(),
            )));
        }
        steps.pr_step = GitPrStep {
            status: GitPrStepStatus::OpenedExisting,
            url: Some(existing.url.clone()),
            number: Some(existing.number),
            base_branch: Some(existing.base_branch.clone()),
            head_branch: Some(existing.head_branch.clone()),
            title: Some(existing.title.clone()),
            summary: Some(existing),
        };
    } else {
        // v1 GitManager.ts:2022-2048 @ 064e2b2814d: use range and template
        // context when writing a new change request; generation errors propagate.
        let generated_pr = if let Some(generator) =
            text.filter(|_| input.pr_title.is_none() && input.pr_body.is_none())
        {
            progress::emit(GitActionProgressEvent::PhaseStarted {
                phase: GitActionProgressPhase::Pr,
                label: "Generating PR content...".to_owned(),
            });
            // Use the same remote for validation, generated context, and the forge target.
            let remote_base = format!("refs/remotes/{base_remote}/{base_branch}");
            let candidate = remote_base.as_str();
            let exists = git
                .run(
                    "git_actions.pr_base_ref",
                    repo_root,
                    &["rev-parse", "--verify", "--quiet", candidate],
                    GitOptions {
                        allow_non_zero_exit: true,
                        env: non_interactive_env(),
                        timeout: Some(QUICK_TIMEOUT),
                        ..Default::default()
                    },
                )
                .await
                .map_err(map_git_error);
            let base_ref = match exists {
                Ok(output) if output.success() => candidate,
                Ok(_) => base_branch.as_str(),
                Err(err) => {
                    steps.pr_step.status = GitPrStepStatus::Unknown("failed".to_owned());
                    return Err(steps.fail(err));
                }
            };
            let range = match text_context::read_range_context(git, repo_root, base_ref).await {
                Ok(context) => context,
                Err(err) => {
                    steps.pr_step.status = GitPrStepStatus::Unknown("failed".to_owned());
                    return Err(steps.fail(err));
                }
            };
            let template = if selected_pr_template.is_some() {
                selected_pr_template.clone()
            } else if options.follow_templates {
                text_context::read_provider_template(
                    git,
                    repo_root,
                    base_ref,
                    options.provider_kind,
                )
                .await
            } else {
                None
            };
            let (mut prompt, schema) = text_generation::pr_prompt(
                &base_branch,
                &branch,
                &text_generation::limit_context(&range.commits, 20_000),
                &text_generation::limit_context(&range.stat, 20_000),
                &text_generation::limit_context(&range.patch, 60_000),
                template.as_deref(),
                options.thread_context.as_deref(),
            );
            let examples = if options.style
                == goat2_contracts::SourceControlWritingStyle::RepoConventions
            {
                text_context::read_style_examples_for_writer(git, repo_root, options.claude_writer)
                    .await
            } else {
                String::new()
            };
            let policy = text_generation::writing_policy(options, true, &examples);
            text_generation::insert_policy(
                &mut prompt,
                &[
                    "\n\nRepository change request template:",
                    "\n\nBEGIN THREAD REFERENCE",
                    "\n\nBase branch:",
                ],
                &policy,
            );
            match text_generation::generate_pr(generator, repo_root, prompt, schema).await {
                Ok(result) => Some(result),
                Err(err) => {
                    steps.pr_step.status = GitPrStepStatus::Unknown("failed".to_owned());
                    return Err(steps.fail(err));
                }
            }
        } else {
            None
        };
        let title = if let Some((title, _)) = &generated_pr {
            title.clone()
        } else if let Some(t) = input.pr_title {
            t
        } else if let Some(subject) = &steps.commit_step.subject {
            subject.clone()
        } else {
            git.lenient(
                "git_actions.pr_title_from_head",
                repo_root,
                &["log", "-1", "--pretty=%s", "HEAD"],
            )
            .await
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| branch.clone())
        };
        let body = generated_pr
            .map(|(_, body)| body)
            .unwrap_or_else(|| input.pr_body.or(selected_pr_template).unwrap_or_default());
        if let Some(target) = input.validated_fork_target.as_ref()
            && let Err(err) = validate_fork_create(git, repo_root, target, &head_remote).await
        {
            return Err(steps.fail(err));
        }
        steps.mutated = true;
        progress::emit(GitActionProgressEvent::PhaseStarted {
            phase: GitActionProgressPhase::Pr,
            label: "Creating pull request...".to_owned(),
        });
        let created = match pr_driver
            .create_pr(
                repo_root,
                CreatePrInput {
                    head_branch: head_branch.clone(),
                    head_remote: head_remote.clone(),
                    base_branch: base_branch.clone(),
                    base_remote: base_remote.clone(),
                    expected_head_sha: None,
                    expected_base_repository: input
                        .validated_fork_target
                        .as_ref()
                        .map(|target| target.parent.clone()),
                    expected_head_repository: input
                        .validated_fork_target
                        .as_ref()
                        .map(|target| target.fork.clone()),
                    title: title.clone(),
                    body,
                    draft: input.pr_draft,
                },
            )
            .await
        {
            Ok(c) => c,
            Err(err) => {
                steps.pr_step.status = GitPrStepStatus::Unknown("failed".to_owned());
                return Err(steps.fail(err));
            }
        };
        steps.pr_step = GitPrStep {
            status: GitPrStepStatus::Created,
            url: Some(created.url.clone()),
            number: Some(created.number),
            base_branch: Some(created.base_branch.clone()),
            head_branch: Some(created.head_branch.clone()),
            title: Some(created.title.clone()),
            summary: Some(created),
        };
    }
    Ok(())
}
