//! Serialized Git mutations: init, delete branch, run action and pull.

use super::*;
use crate::forge::git_actions::pr_create::{self, PrTarget, TargetError};

impl ForgeHost {
    pub async fn resolve_pr_create_target(
        &self,
        cwd: &Path,
        head: Option<&str>,
        base: Option<&str>,
    ) -> Result<PrTarget, TargetError> {
        pr_create::resolve(&self.git, cwd, head, base).await
    }

    /// Serialize the duplicate check and POST with other writes in this repo.
    pub async fn lock_pr_create(&self, target: &PrTarget) -> tokio::sync::OwnedMutexGuard<()> {
        self.repo_lock(target.common.clone()).lock_owned().await
    }

    /// Serialize per repository and run `git apply --check` before patching the index or
    /// worktree.
    pub async fn git_apply_patch(
        &self,
        cwd: PathBuf,
        patch: String,
        action: goat2_contracts::GitApplyPatchAction,
    ) -> Result<goat2_contracts::GitApplyPatchResult, super::super::git_actions::ApplyPatchError>
    {
        use super::super::git_actions::{ApplyPatchError, apply_patch, patch_paths};
        // Refuse a bad patch before touching the repository or its lock.
        patch_paths(&patch)?;
        let lock = resolve_common_dir(&self.git, &cwd)
            .await
            .map_err(ApplyPatchError::Git)?
            .map(|common| self.repo_lock(common));
        let Some(lock) = lock else {
            return Err(ApplyPatchError::NotRepository);
        };
        let _guard = lock.lock().await;
        let result = apply_patch(&self.git, &cwd, &patch, action).await?;
        self.invalidate_discovery_cache(&cwd, None);
        self.vcs_broadcaster.notify_mutation(&cwd);
        Ok(result)
    }

    /// Serialize init with repository writes. Require `cwd` to still resolve to itself and run
    /// there to prevent symlink swaps redirecting `.git`.
    pub async fn git_init(&self, cwd: PathBuf) -> Result<GitInitResult, ForgeHostError> {
        let canonical = tokio::fs::canonicalize(&cwd)
            .await
            .map_err(|_| ForgeHostError::Unavailable("Workspace folder is unavailable.".into()))?;
        if canonical != cwd {
            return Err(ForgeHostError::Precondition(
                "Workspace folder changed while initializing Git.".into(),
            ));
        }
        let target_key = canonical.join(".git");
        let target_guard = self.repo_lock(target_key.clone()).lock_owned().await;
        let common = resolve_common_dir(&self.git, &canonical).await?;
        let common_guard = match common.filter(|key| *key != target_key) {
            Some(key) => Some(self.repo_lock(key).lock_owned().await),
            None => None,
        };
        // Owned guards ride with the git run until git exits (GitOptions::hold_until_exit).
        let held: Arc<dyn std::any::Any + Send + Sync> = Arc::new((target_guard, common_guard));
        let result = init_repository(&self.git, &canonical, Some(held)).await?;
        self.invalidate_discovery_cache(&cwd, None);
        Ok(result)
    }

    /// Delete a local Git branch safely, serialized per repository.
    pub async fn git_delete_branch(
        &self,
        input: DeleteBranchInput,
    ) -> Result<GitDeleteBranchResult, ForgeHostError> {
        let lock = resolve_common_dir(&self.git, &input.cwd)
            .await?
            .map(|common| self.repo_lock(common));
        let _guard = match &lock {
            Some(l) => Some(l.lock().await),
            None => None,
        };
        let cwd = input.cwd.clone();
        let branch = input.branch.clone();
        let result = delete_branch(&self.git, input).await?;
        self.invalidate_discovery_cache(&cwd, Some(&branch));
        self.vcs_broadcaster.notify_mutation(&cwd);
        Ok(result)
    }

    /// Serialize per repository. Link created or opened PRs to `thread_id` and invalidate caches
    /// after push even if later steps fail.
    pub async fn git_run_action(
        &self,
        input: StackedActionInput,
        thread_id: Option<ThreadId>,
    ) -> Result<GitActionResult, GitRunActionError> {
        let lock = self
            .git_repository_lock(&input.cwd)
            .await
            .map_err(|e| GitRunActionError {
                error: e,
                mutated: false,
                completed: None,
            })?;
        let guard = match lock {
            Some(l) => Some(l.lock_owned().await),
            None => None,
        };
        self.git_run_action_guarded(input, thread_id, &GitTextOptions::default(), guard.as_ref())
            .await
    }

    /// Caller holds the mutation guard. Generate missing commit, branch or PR text only when
    /// `HostStatus.gitTextGeneration` is ready.
    pub async fn git_run_action_guarded(
        &self,
        mut input: StackedActionInput,
        thread_id: Option<ThreadId>,
        options: &GitTextOptions,
        _guard: Option<&tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<GitActionResult, GitRunActionError> {
        if !crate::forge::git_actions::progress::admission_allowed() {
            return Err(GitRunActionError {
                error: ForgeHostError::NotAllowed(
                    "peer authorization revoked before command admission".to_owned(),
                ),
                mutated: false,
                completed: None,
            });
        }
        let cwd = input.cwd.clone();
        // Never trust a client-supplied remote as the parent. Re-read the parent and bind both
        // repository identities before any branch, commit, or push mutation.
        input.validated_fork_target = None;
        if input.pr_target_parent {
            let target = async {
                if !matches!(input.action, goat2_contracts::GitStackedAction::CreatePr | goat2_contracts::GitStackedAction::CommitPushPr) {
                    return Err(ForgeHostError::InvalidRequest("The fork parent is only available when creating a pull request.".into()));
                }
                let verified = self.git_repository_parent(&cwd).await?;
                let parent = verified.parent.as_ref().ok_or_else(|| ForgeHostError::Precondition("This repository is not a fork with a known parent.".into()))?;
                let remote = self.git_repository_parent_remote(&cwd, &verified).await?.ok_or_else(|| ForgeHostError::Precondition("Add and fetch a remote for the fork parent before creating a pull request there.".into()))?;
                Ok(crate::forge::git_actions::ValidatedForkTarget {
                    remote,
                    primary_remote: verified.remote,
                    parent: format!("{}/{parent}", verified.host),
                    fork: format!("{}/{}", verified.host, verified.repository),
                })
            }.await.map_err(|error| GitRunActionError { error, mutated: false, completed: None })?;
            input.validated_fork_target = Some(target);
        }
        match run_stacked_action_with_text_options(
            &self.git,
            self.pr_driver.as_ref(),
            self.text_generator
                .as_deref()
                .filter(|generator| generator.available()),
            input,
            options,
        )
        .await
        {
            Ok(result) => {
                if let Some(summary) = result.pr.summary.clone() {
                    self.invalidate_discovery_cache(&cwd, Some(&summary.head_branch));
                    let pr_ref = PullRequestRef {
                        cwd: cwd.clone(),
                        host: summary.host.clone(),
                        repository: summary.repository.clone(),
                        number: summary.number,
                    };
                    if let Some(tid) = thread_id.clone() {
                        // Discovery respects tombstones when opening an existing PR or racing an
                        // unlink. New PRs link immediately.
                        let touched = self.link_discovered_prs(&tid, &cwd, vec![summary], None);
                        if touched.is_empty() {
                            self.invalidate_pr(&pr_ref);
                        }
                    } else {
                        self.invalidate_pr(&pr_ref);
                    }
                } else if result.push.status == GitPushStepStatus::Pushed
                    || result.commit.status == goat2_contracts::GitCommitStepStatus::Created
                {
                    self.invalidate_discovery_cache(&cwd, None);
                    self.invalidate_linked_for_cwd(&cwd, thread_id.as_ref());
                }
                self.vcs_broadcaster.notify_mutation(&cwd);
                Ok(result)
            }
            Err(failure) => {
                // Even if PR creation failed after push succeeded, invalidate linked PR surfaces!
                if failure.push.status == GitPushStepStatus::Pushed
                    || failure.commit.status == goat2_contracts::GitCommitStepStatus::Created
                {
                    self.invalidate_discovery_cache(&cwd, None);
                    self.invalidate_linked_for_cwd(&cwd, thread_id.as_ref());
                }
                if failure.mutated {
                    self.vcs_broadcaster.notify_mutation(&cwd);
                }
                let completed = failure.mutated.then(|| {
                    json!({
                        "completed": {
                            "branch": failure.branch,
                            "commit": failure.commit,
                            "push": failure.push,
                            "pr": failure.pr,
                        }
                    })
                });
                Err(GitRunActionError {
                    error: failure.error.into(),
                    mutated: failure.mutated,
                    completed,
                })
            }
        }
    }

    /// Read a strictly validated commit, commit:path, or index-stage:path through the Forge
    /// `git show` guard.
    pub async fn git_show(
        &self,
        cwd: &Path,
        spec: &str,
        max_bytes: Option<usize>,
    ) -> Result<Vec<u8>, crate::forge::git_show_guard::GitShowError> {
        let validated = crate::forge::git_show_guard::ValidatedGitShowSpec::parse(spec)?;
        crate::forge::git_show_guard::git_show_bytes(&self.git, cwd, &validated, max_bytes).await
    }

    /// Pull under the same repository lock used by other Git mutations.
    pub async fn git_pull(
        &self,
        cwd: PathBuf,
        thread_id: Option<ThreadId>,
    ) -> Result<GitPullResult, GitActionError> {
        let lock = resolve_common_dir(&self.git, &cwd)
            .await?
            .map(|common| self.repo_lock(common));
        let _guard = match &lock {
            Some(lock) => Some(lock.lock().await),
            None => None,
        };
        let result = crate::forge::git_actions::pull_current_branch(&self.git, &cwd).await?;
        self.invalidate_discovery_cache(&cwd, None);
        self.invalidate_linked_for_cwd(&cwd, thread_id.as_ref());
        self.vcs_broadcaster.notify_mutation(&cwd);
        Ok(result)
    }
}
