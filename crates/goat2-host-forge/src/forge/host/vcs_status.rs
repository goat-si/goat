//! Live VCS status subscriptions, upstream refresh and Git status reads.

use super::*;

/// Resolve `<common_dir>` directly from a known repository root without spawning
/// `git rev-parse --git-common-dir`, bailing out to `None` (git-spawn fallback) when `GIT_DIR` /
/// `GIT_COMMON_DIR` overrides are active or `.git` / `commondir` is a symlink or unreadable.
fn resolve_common_dir_fast(root: &Path) -> Option<PathBuf> {
    if std::env::var_os("GIT_DIR").is_some() || std::env::var_os("GIT_COMMON_DIR").is_some() {
        return None;
    }
    let dot_git = root.join(".git");
    let meta = std::fs::symlink_metadata(&dot_git).ok()?;
    if meta.is_symlink() {
        return None;
    }
    let git_dir = if meta.is_dir() {
        dot_git
    } else if meta.is_file() {
        let raw = std::fs::read_to_string(&dot_git).ok()?;
        let target = raw.trim().strip_prefix("gitdir:")?.trim();
        if target.is_empty() {
            return None;
        }
        let target_path = Path::new(target);
        let resolved = if target_path.is_absolute() {
            target_path.to_path_buf()
        } else {
            root.join(target_path)
        };
        if !resolved.is_dir() {
            return None;
        }
        resolved
    } else {
        return None;
    };
    let commondir_path = git_dir.join("commondir");
    let common_dir = match std::fs::symlink_metadata(&commondir_path) {
        Ok(meta) if meta.is_file() && !meta.is_symlink() => {
            let raw = std::fs::read_to_string(&commondir_path).ok()?;
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return None;
            }
            let rel = Path::new(trimmed);
            let resolved = if rel.is_absolute() {
                rel.to_path_buf()
            } else {
                git_dir.join(rel)
            };
            if !resolved.is_dir() {
                return None;
            }
            resolved
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => git_dir,
        _ => return None,
    };
    Some(std::fs::canonicalize(&common_dir).unwrap_or(common_dir))
}

fn pending_publish_from_common(
    common: &Path,
) -> Result<Option<goat2_contracts::PendingRepositoryPublish>, ForgeHostError> {
    if let Some(intent) = publish_fence::read(common).map_err(ForgeHostError::Failed)?
        && intent.stage != publish_fence::Stage::Pushed
    {
        return Ok(Some(goat2_contracts::PendingRepositoryPublish {
            repository: intent.repository,
            expected_account: intent.expected_account,
            visibility: intent.visibility,
            remote_name: intent.remote_name,
            protocol: intent.protocol,
            stage: match intent.stage {
                publish_fence::Stage::Prepared => goat2_contracts::PendingPublishStage::Prepared,
                publish_fence::Stage::Creating => goat2_contracts::PendingPublishStage::Creating,
                publish_fence::Stage::Created => goat2_contracts::PendingPublishStage::Created,
                publish_fence::Stage::RemoteAdded => {
                    goat2_contracts::PendingPublishStage::RemoteAdded
                }
                publish_fence::Stage::Pushed => {
                    return Err(ForgeHostError::Failed(
                        "Invalid publish recovery state.".into(),
                    ));
                }
            },
        }));
    }
    Ok(None)
}

impl ForgeHost {
    /// Update the live automatic background Git fetch interval (milliseconds; 0 disables
    /// periodic background upstream fetches while leaving explicit refreshes enabled).
    pub fn set_automatic_git_fetch_interval(&self, interval_ms: u32) {
        let _ = self.automatic_git_fetch_interval_tx.send(interval_ms);
    }

    /// Open a ref-counted live VCS status subscription for `cwd`.
    pub async fn subscribe_vcs_status(
        &self,
        cwd: &Path,
        include_branch_changes: bool,
    ) -> Result<VcsStatusSubscription, ForgeHostError> {
        self.vcs_broadcaster
            .subscribe_status(cwd, include_branch_changes)
            .await
            .map_err(Into::into)
    }

    /// Open a lightweight ref-counted live current-branch subscription for `cwd`.
    pub async fn subscribe_vcs_branch(
        &self,
        cwd: &Path,
    ) -> Result<VcsBranchSubscription, ForgeHostError> {
        self.vcs_broadcaster
            .subscribe_branch(cwd)
            .await
            .map_err(Into::into)
    }

    /// OS events delivered to the live VCS watchers for `cwd` (observability for
    /// live tests; see `VcsStatusBroadcaster::watcher_event_counts`).
    #[doc(hidden)]
    pub fn vcs_watcher_event_counts(&self, cwd: &Path) -> VcsWatcherEventCounts {
        self.vcs_broadcaster.watcher_event_counts(cwd)
    }

    /// Explicit user-triggered isolated upstream fetch that broadcasts any updated status to
    /// active `subscribe_vcs_status` subscribers and returns the fresh status snapshot.
    pub async fn vcs_refresh_upstream(
        &self,
        cwd: &Path,
        thread_id: Option<&ThreadId>,
        include_pr: bool,
        include_branch_changes: bool,
    ) -> Result<GitStatusResult, ForgeHostError> {
        let mut status = self
            .vcs_broadcaster
            .refresh_upstream_now(cwd, include_branch_changes)
            .await?;
        if status.is_repo {
            self.attach_publish_pending(cwd, &mut status).await;
        }
        if include_pr && status.is_repo {
            self.enrich_status_pr(cwd, thread_id, &mut status).await;
        }
        Ok(status)
    }

    /// Populate `publish_pending` from the repository publish journal when present.
    pub async fn attach_publish_pending(&self, cwd: &Path, status: &mut GitStatusResult) {
        if !status.is_repo {
            return;
        }
        if let Ok(pending) = self
            .pending_publish_for_status(cwd, status.working_tree.root_path.as_deref())
            .await
        {
            status.publish_pending = pending.map(Box::new);
        }
    }

    async fn pending_publish_for_status(
        &self,
        cwd: &Path,
        root_path: Option<&str>,
    ) -> Result<Option<goat2_contracts::PendingRepositoryPublish>, ForgeHostError> {
        if let Some(common) = root_path.map(Path::new).and_then(resolve_common_dir_fast) {
            return pending_publish_from_common(&common);
        }
        Box::pin(self.pending_publish(cwd)).await
    }

    /// Attach linked or open PR summary to a status snapshot when requested (`include_pr`).
    pub async fn enrich_status_pr(
        &self,
        cwd: &Path,
        thread_id: Option<&ThreadId>,
        status: &mut GitStatusResult,
    ) {
        if !status.is_repo {
            return;
        }
        let mut fallback_linked: Option<PullRequestSummary> = None;
        if let Some(tid) = thread_id
            && let Some(branch) = status.ref_name.as_deref()
        {
            let linked = self.linked_thread_prs(tid);
            let matching: Vec<&LinkedPullRequest> = linked
                .iter()
                .filter(|l| l.summary.head_branch == branch)
                .collect();
            if let Some(open_matched) = matching
                .iter()
                .rev()
                .find(|l| l.summary.state == PullRequestState::Open)
            {
                status.pr = Some(open_matched.summary.clone());
                return;
            }
            fallback_linked = matching.last().map(|l| l.summary.clone());
        }
        if let Some(branch) = status.ref_name.as_deref()
            && status.has_upstream
            && let Ok(found_list) = self.discover_open_prs_cached(cwd, branch).await
            && !found_list.is_empty()
        {
            if let Some(tid) = thread_id {
                self.link_discovered_prs(tid, cwd, found_list.clone(), None);
                // Re-read current visible links under the lock so a concurrent unlink or
                // forget during discovery can never leak a dismissed PR while preserving
                // discovery order.
                let visible_keys: std::collections::HashSet<(String, String, NonZeroU32)> = self
                    .linked_thread_prs(tid)
                    .into_iter()
                    .map(|l| l.identity_key())
                    .collect();
                if let Some(first_visible) = found_list.into_iter().find(|found| {
                    visible_keys.contains(&pr_identity_key(
                        &found.host,
                        &found.repository,
                        found.number,
                    ))
                }) {
                    status.pr = Some(first_visible);
                    return;
                }
            } else {
                status.pr = found_list.into_iter().next();
                return;
            }
        }
        if let Some(fallback) = fallback_linked {
            let fallback_key =
                pr_identity_key(&fallback.host, &fallback.repository, fallback.number);
            let still_visible = match thread_id {
                Some(tid) => self
                    .linked_thread_prs(tid)
                    .iter()
                    .any(|l| l.identity_key() == fallback_key),
                None => true,
            };
            if still_visible {
                status.pr = Some(fallback);
            }
        }
    }

    /// Read local Git status (and optionally attach linked/open PR summary).
    /// Best-effort isolated non-interactive upstream fetch for `cwd` (never locks working tree
    /// or writes `FETCH_HEAD`).
    pub async fn refresh_upstream(&self, cwd: &Path) -> UpstreamRefreshOutcome {
        let outcome = self.upstream_fetcher.refresh_for_cwd(&self.git, cwd).await;
        if outcome == UpstreamRefreshOutcome::Updated {
            self.vcs_broadcaster.notify_upstream_updated(cwd).await;
        }
        outcome
    }

    pub async fn git_status(
        &self,
        cwd: &Path,
        thread_id: Option<&ThreadId>,
        include_pr: bool,
    ) -> Result<GitStatusResult, ForgeHostError> {
        self.git_status_with_options(
            cwd,
            thread_id,
            GitStatusReadOptions {
                include_pr,
                include_branch_changes: false,
                refresh_upstream: false,
            },
        )
        .await
    }

    pub async fn git_status_with_options(
        &self,
        cwd: &Path,
        thread_id: Option<&ThreadId>,
        options: GitStatusReadOptions,
    ) -> Result<GitStatusResult, ForgeHostError> {
        if options.refresh_upstream {
            let _ = self.refresh_upstream(cwd).await;
            if options.include_pr {
                self.invalidate_discovery_cache(cwd, None);
            }
        }
        let mut status = crate::forge::git_actions::read_status_for_request(
            &self.git,
            cwd,
            GitStatusOptions {
                include_branch_changes: options.include_branch_changes,
            },
            options.refresh_upstream,
        )
        .await?;
        // Boxed helper: an inline publish-fence read grows every git_status future on the remote panel path.
        if status.is_repo {
            status.publish_pending = self
                .pending_publish_for_status(cwd, status.working_tree.root_path.as_deref())
                .await?
                .map(Box::new);
        }
        if options.include_pr && status.is_repo {
            self.enrich_status_pr(cwd, thread_id, &mut status).await;
        }
        Ok(status)
    }

    /// Read the primary remote's authoritative GitHub fork parent on demand.
    pub async fn git_repository_parent(
        &self,
        cwd: &Path,
    ) -> Result<VerifiedRepositoryParent, ForgeHostError> {
        let remotes = crate::forge::git_actions::list_remotes(&self.git, cwd).await?;
        let remote = crate::worktree::default_branch::resolve_primary_remote(&remotes)
            .ok_or(ForgeError::NoRepository)?;
        let url = self
            .git
            .stdout(
                "repository parent remote",
                cwd,
                &["remote", "get-url", remote],
            )
            .await
            .map_err(|_| ForgeError::NoRepository)?;
        let (host, repository) = parse_origin(&url).ok_or(ForgeError::NoRepository)?;
        let verified_host = host.clone();
        let verified_remote = remote.to_owned();
        let service = self.service.as_ref().ok_or(ForgeError::Unavailable)?;
        let request = crate::forge::RepositoryRef {
            cwd: cwd.to_path_buf(),
            host,
            repository,
        };
        let read = if service.is_scoped() {
            let (source, _) = self
                .resolve_credential_source(Some(&request.host), Some(&request.repository))
                .await?;
            service
                .read_repository_parent_scoped(
                    request,
                    ExecutionContext {
                        execution: LOCAL_EXECUTION_CONTEXT.to_owned(),
                        operation: ForgeOperation::RepositoryParent,
                    },
                    source,
                )
                .await
        } else {
            service.read_repository_parent_fake(request).await
        };
        match read {
            Ok(ForgeRead::RepositoryParent(result)) => Ok(VerifiedRepositoryParent {
                host: verified_host,
                remote: verified_remote,
                repository: result.repository,
                parent: result.parent,
            }),
            Ok(_) => Err(ForgeHostError::Failed(
                "unexpected repository parent response".into(),
            )),
            Err(error) => Err(error.into()),
        }
    }

    /// Find a local fetch remote for the authoritative parent, on the same GitHub host.
    pub async fn git_repository_parent_remote(
        &self,
        cwd: &Path,
        verified: &VerifiedRepositoryParent,
    ) -> Result<Option<String>, ForgeHostError> {
        let remotes = crate::forge::git_actions::list_remotes(&self.git, cwd).await?;
        if remotes.len() > 64 {
            return Err(ForgeHostError::Precondition(
                "Too many Git remotes to select the fork parent.".into(),
            ));
        }
        let primary = crate::worktree::default_branch::resolve_primary_remote(&remotes)
            .ok_or(ForgeError::NoRepository)?;
        let primary_url = self
            .git
            .stdout(
                "fork primary remote",
                cwd,
                &["remote", "get-url", "--", primary],
            )
            .await
            .map_err(|_| ForgeError::NoRepository)?;
        let (host, repository) = parse_origin(&primary_url).ok_or(ForgeError::NoRepository)?;
        if primary != verified.remote
            || !host.eq_ignore_ascii_case(&verified.host)
            || !repository.eq_ignore_ascii_case(&verified.repository)
        {
            return Err(ForgeHostError::Precondition(
                "The fork remote changed while resolving the target.".into(),
            ));
        }
        let Some(parent) = verified.parent.as_deref() else {
            return Ok(None);
        };
        for remote in remotes {
            let url = self
                .git
                .stdout(
                    "fork parent remote",
                    cwd,
                    &["remote", "get-url", "--", &remote],
                )
                .await
                .map_err(|_| ForgeError::Transport)?;
            if parse_origin(&url).is_some_and(|(host, repository)| {
                host.eq_ignore_ascii_case(&verified.host) && repository.eq_ignore_ascii_case(parent)
            }) {
                return Ok(Some(remote));
            }
        }
        Ok(None)
    }

    /// Resolve the actual checkout containing a Git command's working directory.
    pub async fn git_worktree_root(&self, cwd: &Path) -> Result<PathBuf, ForgeHostError> {
        Ok(ensure_repo_root(&self.git, cwd).await?)
    }

    /// The lock shared by Git mutations in this repository.
    pub async fn git_repository_lock(
        &self,
        cwd: &Path,
    ) -> Result<Option<Arc<tokio::sync::Mutex<()>>>, ForgeHostError> {
        Ok(resolve_common_dir(&self.git, cwd)
            .await?
            .map(|common| self.repo_lock(common)))
    }

    /// Create a local Git branch, serialized per repository.
    pub async fn git_create_branch(
        &self,
        input: CreateBranchInput,
    ) -> Result<GitCreateBranchResult, ForgeHostError> {
        let lock = self.git_repository_lock(&input.cwd).await?;
        let guard = match lock {
            Some(l) => Some(l.lock_owned().await),
            None => None,
        };
        self.git_create_branch_guarded(input, guard.as_ref()).await
    }

    /// Run while the caller retains the repository mutation guard.
    pub async fn git_create_branch_guarded(
        &self,
        input: CreateBranchInput,
        _guard: Option<&tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<GitCreateBranchResult, ForgeHostError> {
        let cwd = input.cwd.clone();
        let checkout = input.checkout;
        let result = create_branch(&self.git, input).await?;
        if checkout {
            self.invalidate_discovery_cache(&cwd, None);
        }
        self.vcs_broadcaster.notify_mutation(&cwd);
        Ok(result)
    }

    /// Switch to an existing local branch or track a remote-tracking branch, serialized per
    /// repository.
    pub async fn git_checkout_branch(
        &self,
        input: CheckoutBranchInput,
    ) -> Result<GitCheckoutBranchResult, ForgeHostError> {
        let lock = self.git_repository_lock(&input.cwd).await?;
        let guard = match lock {
            Some(l) => Some(l.lock_owned().await),
            None => None,
        };
        self.git_checkout_branch_guarded(input, guard.as_ref())
            .await
    }

    /// Run while the caller retains the repository mutation guard.
    pub async fn git_checkout_branch_guarded(
        &self,
        input: CheckoutBranchInput,
        _guard: Option<&tokio::sync::OwnedMutexGuard<()>>,
    ) -> Result<GitCheckoutBranchResult, ForgeHostError> {
        let cwd = input.cwd.clone();
        let result = checkout_branch(&self.git, input).await?;
        self.invalidate_discovery_cache(&cwd, None);
        self.vcs_broadcaster.notify_mutation(&cwd);
        Ok(result)
    }
}
