//! Stacked local Git actions (commit, push, create PR and their combinations): admission first,
//! then the mutating steps with partial-failure tracking.

use super::*;

mod admission;
mod commit;
mod pr;

/// Run a stacked local Git action (`commit`, `push`, `create_pr`, `commit_push`, `commit_push_pr`),
/// matching v1 `GitManager.runStackedAction` (`GitManager.ts:2955-3150`).
///
/// All pre-mutation preconditions (commit message, feature-branch validity & dirty tree,
/// selective-staging merge/cherry-pick/revert state, remote existence, `head != base`, and forge
/// readiness) are validated BEFORE any repository mutation occurs.
pub async fn run_stacked_action(
    git: &Git,
    pr_driver: &dyn ForgePrDriver,
    input: StackedActionInput,
) -> Result<GitActionResult, GitActionFailure> {
    run_stacked_action_with_text(git, pr_driver, None, input).await
}

pub async fn run_stacked_action_with_text(
    git: &Git,
    pr_driver: &dyn ForgePrDriver,
    text: Option<&dyn text_generation::GitTextGenerator>,
    input: StackedActionInput,
) -> Result<GitActionResult, GitActionFailure> {
    run_stacked_action_with_text_options(git, pr_driver, text, input, &GitTextOptions::default())
        .await
}

/// Emits `ActionStarted` once, before the first phase of a stacked action runs.
struct ActionStart {
    started: bool,
    kind: GitStackedAction,
    feature_branch: bool,
}

impl ActionStart {
    fn new(kind: GitStackedAction, feature_branch: bool) -> Self {
        Self {
            started: false,
            kind,
            feature_branch,
        }
    }

    fn ensure(&mut self) {
        if !self.started {
            self.started = true;
            progress::emit(GitActionProgressEvent::ActionStarted {
                phases: progress::phases_for_action(self.kind, self.feature_branch),
            });
        }
    }
}

/// What admission checked and resolved before the first repository mutation.
struct StackedPlan {
    repo_root: PathBuf,
    wants_commit: bool,
    wants_push: bool,
    wants_pr: bool,
    branch_phase_announced: bool,
    skip_selected_commit: bool,
    validated_feature_branch: Option<String>,
    parsed_commit_message: Option<(String, String)>,
    resolved_pr_base: Option<(String, String)>,
    selected_pr_template: Option<String>,
}

/// The inputs every mutating step shares.
#[derive(Clone, Copy)]
struct StackedContext<'a> {
    git: &'a Git,
    pr_driver: &'a dyn ForgePrDriver,
    text: Option<&'a dyn text_generation::GitTextGenerator>,
    options: &'a GitTextOptions,
    repo_root: &'a Path,
}

/// The step results so far; a failure after admission reports all of them.
struct StackedSteps {
    mutated: bool,
    branch_step: GitBranchStep,
    commit_step: GitCommitStep,
    push_step: GitPushStep,
    pr_step: GitPrStep,
}

impl StackedSteps {
    fn new() -> Self {
        Self {
            mutated: false,
            branch_step: GitBranchStep {
                status: GitBranchStepStatus::SkippedNotRequested,
                name: None,
            },
            commit_step: GitCommitStep {
                status: GitCommitStepStatus::SkippedNotRequested,
                commit_sha: None,
                subject: None,
            },
            push_step: GitPushStep {
                status: GitPushStepStatus::SkippedNotRequested,
                branch: None,
                upstream_branch: None,
                set_upstream: None,
            },
            pr_step: GitPrStep {
                status: GitPrStepStatus::SkippedNotRequested,
                url: None,
                number: None,
                base_branch: None,
                head_branch: None,
                title: None,
                summary: None,
            },
        }
    }

    fn fail(&self, error: GitActionError) -> GitActionFailure {
        self.fail_with(error, self.mutated)
    }

    fn fail_with(&self, error: GitActionError, mutated: bool) -> GitActionFailure {
        GitActionFailure {
            error,
            mutated,
            branch: self.branch_step.clone(),
            commit: self.commit_step.clone(),
            push: self.push_step.clone(),
            pr: self.pr_step.clone(),
        }
    }
}

pub async fn run_stacked_action_with_text_options(
    git: &Git,
    pr_driver: &dyn ForgePrDriver,
    text: Option<&dyn text_generation::GitTextGenerator>,
    mut input: StackedActionInput,
    options: &GitTextOptions,
) -> Result<GitActionResult, GitActionFailure> {
    let action_kind = input.action;
    let mut started = ActionStart::new(action_kind, input.feature_branch);
    let StackedPlan {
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
    } = admission::admit(git, pr_driver, text, &mut input, options, &mut started).await?;
    let ctx = StackedContext {
        git,
        pr_driver,
        text,
        options,
        repo_root: &repo_root,
    };

    // -------------------- Mutating steps with partial-failure tracking --------------------
    started.ensure();
    let mut steps = StackedSteps::new();
    let mut pushed_head: Option<(String, String)> = None;

    // Step 1: Optional feature branch creation (v1 GitManager.ts:3041-3060).
    if let Some(name) = validated_feature_branch {
        if !branch_phase_announced {
            progress::emit(GitActionProgressEvent::PhaseStarted {
                phase: GitActionProgressPhase::Branch,
                label: "Preparing feature branch...".to_owned(),
            });
        }
        steps.mutated = true;
        if let Err(err) = trace2::run_git_with_hook_progress(
            git,
            "git_actions.checkout_feature_branch",
            &repo_root,
            &["checkout", "-b", name.as_str()],
            GitOptions {
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
            true,
        )
        .await
        .map_err(map_git_error)
        {
            return Err(steps.fail(err));
        }
        steps.branch_step = GitBranchStep {
            status: GitBranchStepStatus::Created,
            name: Some(name),
        };
    }

    // Step 2: Commit (v1 GitVcsDriverCore.ts:2361-2430,2518-2553, GitManager.ts:2102-2211).
    if wants_commit && skip_selected_commit {
        steps.commit_step = GitCommitStep {
            status: GitCommitStepStatus::SkippedNoChanges,
            commit_sha: None,
            subject: None,
        };
    } else if wants_commit {
        commit::run_commit_step(&ctx, &input, parsed_commit_message, &mut steps).await?;
    }

    // Step 3: Push (v1 GitVcsDriverCore.ts:2568-2710).
    if wants_push {
        pushed_head = run_push_step(&ctx, &input, &mut steps).await?;
    }

    // Step 4: Create or open existing PR (v1 GitManager.ts:2213-2347).
    if wants_pr {
        pr::run_pr_step(
            &ctx,
            input,
            resolved_pr_base,
            pushed_head,
            selected_pr_template,
            &mut steps,
        )
        .await?;
    }

    Ok(GitActionResult {
        action: action_kind,
        branch: steps.branch_step,
        commit: steps.commit_step,
        push: steps.push_step,
        pr: steps.pr_step,
    })
}

async fn run_push_step(
    ctx: &StackedContext<'_>,
    input: &StackedActionInput,
    steps: &mut StackedSteps,
) -> Result<Option<(String, String)>, GitActionFailure> {
    let StackedContext { git, repo_root, .. } = *ctx;
    let pushed_head: Option<(String, String)>;
    progress::emit(GitActionProgressEvent::PhaseStarted {
        phase: GitActionProgressPhase::Push,
        label: "Pushing...".to_owned(),
    });
    let details = match read_git_status(git, repo_root).await {
        Ok(d) => d,
        Err(err) => {
            return Err(steps.fail(err));
        }
    };
    let branch = match details
        .ref_name
        .clone()
        .or_else(|| steps.branch_step.name.clone())
    {
        Some(b) => b,
        None => {
            return Err(steps.fail(GitActionError::Precondition(
                "Cannot push from detached HEAD.".to_owned(),
            )));
        }
    };
    if let Err(err) = validate_ref_name(&branch, "branch") {
        return Err(steps.fail(err));
    }

    // v1 GitVcsDriverCore.ts:2161-2346 @ 064e2b2814d.
    // Conservatively mark an attempted push as mutated: it may have reached the remote
    // or preserved base configuration before an error was returned.
    let pinned_destination = if let Some(target) = input.validated_fork_target.as_ref() {
        match validate_fork_destination(git, repo_root, target, &branch, details.has_upstream).await
        {
            Ok(destination) => Some(destination),
            Err(error) => {
                return Err(steps.fail(error));
            }
        }
    } else {
        None
    };
    match push::execute(
        git,
        repo_root,
        &branch,
        &details,
        pinned_destination,
        input.validated_fork_target.as_ref(),
        ctx.options.cancel.as_ref(),
    )
    .await
    {
        Ok((step, remote, head)) => {
            if step.status == GitPushStepStatus::Pushed {
                steps.mutated = true;
            }
            steps.push_step = step;
            pushed_head = Some((remote, head));
        }
        Err(failure) => {
            steps.push_step.status = if failure.pushed {
                GitPushStepStatus::Pushed
            } else {
                GitPushStepStatus::Unknown("failed".to_owned())
            };
            if failure.pushed {
                steps.push_step.branch = Some(branch.clone());
            }
            return Err(steps.fail_with(failure.error, true));
        }
    }
    Ok(pushed_head)
}
