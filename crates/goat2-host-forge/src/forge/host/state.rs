//! ForgeHost accessors, lifecycle, repository locks and credential source resolution.

use super::*;
use crate::forge::credentials::CredentialSnapshot;

type ResolvedSource = (
    Arc<dyn CredentialSource>,
    Option<String>,
    Option<CredentialSnapshot>,
);

fn source_error(failure: SourceFailure) -> ForgeHostError {
    match failure {
        SourceFailure::Host(error) => error,
        SourceFailure::Cli(problem) => ForgeHostError::Unavailable(problem.message()),
        SourceFailure::Azure(problem) => ForgeHostError::Unavailable(problem.message()),
    }
}

impl ForgeHost {
    /// Whether `host_status.forge` can advertise a configured service.
    pub fn serves_forge(&self) -> bool {
        self.service.is_some()
    }

    /// Run named PR requests from a local `cwd` or fall back to the data folder, where host
    /// credentials resolve without a checkout.
    pub async fn credential_context_cwd(&self, cwd: &Path) -> PathBuf {
        // Skip repeated disk probes for watches already using the data folder.
        if cwd == self.data_dir || is_local_folder(cwd).await {
            cwd.to_path_buf()
        } else {
            self.data_dir.clone()
        }
    }

    /// Use the data folder for unattended reads that would prompt for macOS volume access.
    pub async fn background_context_cwd(&self, cwd: &Path) -> PathBuf {
        if goat2_engine_api::external_volume::background_may_read(cwd) {
            self.credential_context_cwd(cwd).await
        } else {
            self.data_dir.clone()
        }
    }

    /// Headless discovery needs a service or injected PR driver to avoid ambient `gh` in
    /// isolation.
    pub fn can_discover_prs(&self) -> bool {
        self.service.is_some() || self.has_explicit_pr_driver
    }

    pub fn poll_cadence(&self) -> ForgePollCadence {
        self.poll
    }

    pub fn active_surface_count(&self) -> usize {
        self.active_surfaces.load(Ordering::SeqCst)
    }

    pub fn credentials(&self) -> Option<Arc<CredentialStore>> {
        self.credentials.clone()
    }

    /// Sign-in for `forge_github_app` and [GithubAppCredentials::source_for_host]. Absent if the
    /// store is unavailable or disabled in tests.
    pub fn github_app(&self) -> Option<&GithubAppCredentials> {
        self.github_app.as_ref()
    }

    pub fn subscribe_invalidations(&self) -> broadcast::Receiver<PullRequestRef> {
        self.pr_invalidated.subscribe()
    }

    pub fn pr_refresh_epoch(&self) -> u64 {
        *self.pr_refresh_tx.borrow()
    }

    pub fn subscribe_refreshes(&self) -> watch::Receiver<u64> {
        self.pr_refresh_tx.subscribe()
    }

    /// Serialize updates with `send_modify` to retain the epoch even without receivers (v1
    /// `PullRequestService.subscribeRefreshes`).
    pub fn bump_refresh_epoch(&self) -> u64 {
        let mut next = 0;
        self.pr_refresh_tx.send_modify(|epoch| {
            *epoch = epoch
                .saturating_add(1)
                .min(goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER);
            next = *epoch;
        });
        next
    }

    /// Shut down all native forge backends.
    pub async fn shutdown(&self) {
        if let Some(router) = &self.router {
            router.shutdown().await;
        }
    }

    /// Pending publish stage for `git_status`.
    pub(super) async fn pending_publish(
        &self,
        cwd: &Path,
    ) -> Result<Option<goat2_contracts::PendingRepositoryPublish>, ForgeHostError> {
        if let Some(common) = resolve_common_dir(&self.git, cwd).await?
            && let Some(intent) = publish_fence::read(&common).map_err(ForgeHostError::Failed)?
            && intent.stage != publish_fence::Stage::Pushed
        {
            return Ok(Some(goat2_contracts::PendingRepositoryPublish {
                repository: intent.repository,
                expected_account: intent.expected_account,
                visibility: intent.visibility,
                remote_name: intent.remote_name,
                protocol: intent.protocol,
                stage: match intent.stage {
                    publish_fence::Stage::Prepared => {
                        goat2_contracts::PendingPublishStage::Prepared
                    }
                    publish_fence::Stage::Creating => {
                        goat2_contracts::PendingPublishStage::Creating
                    }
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

    pub(super) fn repo_lock(&self, common_dir: PathBuf) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self
            .repo_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        locks.retain(|_, weak| weak.strong_count() > 0);
        if let Some(existing) = locks.get(&common_dir).and_then(std::sync::Weak::upgrade) {
            return existing;
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        locks.insert(common_dir, Arc::downgrade(&lock));
        lock
    }

    /// The per-repository write lock, for tests that check a cancelled write still holds it.
    #[cfg(all(test, unix))]
    pub(crate) fn repo_lock_for_tests(&self, key: PathBuf) -> Arc<tokio::sync::Mutex<()>> {
        self.repo_lock(key)
    }

    /// Prefer stored credentials over provider logins.
    pub(super) async fn resolve_credential_source(
        &self,
        host: Option<&str>,
        repository: Option<&str>,
    ) -> Result<(Arc<dyn CredentialSource>, Option<String>), ForgeHostError> {
        self.resolve_credential_source_typed(host, repository)
            .await
            .map_err(source_error)
    }

    /// Reuse the CLI snapshot from selection or `sweep` to avoid a second login read.
    pub(super) async fn resolve_credential_snapshot(
        &self,
        host: &str,
        repository: &str,
        sweep: Option<&ForgeCredentialSweep>,
    ) -> Result<(Arc<dyn CredentialSource>, CredentialSnapshot), ForgeHostError> {
        let (source, _, read) = self
            .resolve_credential(Some(host), Some(repository), sweep)
            .await
            .map_err(source_error)?;
        let snapshot = match read {
            Some(snapshot) => snapshot,
            None => source.snapshot().await.map_err(|_| {
                ForgeHostError::Unavailable("forge credential unavailable".to_owned())
            })?,
        };
        Ok((source, snapshot))
    }

    pub(super) async fn resolve_credential_source_typed(
        &self,
        host: Option<&str>,
        repository: Option<&str>,
    ) -> Result<(Arc<dyn CredentialSource>, Option<String>), SourceFailure> {
        let (source, authority, _) = self.resolve_credential(host, repository, None).await?;
        Ok((source, authority))
    }

    async fn resolve_credential(
        &self,
        host: Option<&str>,
        repository: Option<&str>,
        sweep: Option<&ForgeCredentialSweep>,
    ) -> Result<ResolvedSource, SourceFailure> {
        if let Some(src) = &self.credential_source {
            return Ok((src.clone(), host.map(str::to_owned), None));
        }
        let store = self.credentials.as_ref();
        if let Some(host) = host {
            let normalized = crate::forge::cli_credentials::normalize_host(host)
                .ok_or(SourceFailure::Cli(CliCredentialProblem::InvalidHost))?;
            if let Some(store) = store {
                let origin = format!("https://{normalized}");
                if let Some(id) = store.find_for_origin(&origin).map_err(|_| {
                    ForgeHostError::Unavailable("forge credential unavailable".to_owned())
                })? {
                    return Ok((
                        Arc::new(store.source(id, self.secret_reader.clone())),
                        Some(host.to_owned()),
                        None,
                    ));
                }
            }
            // Validate the organization before spawning Azure CLI
            // (`docs/design/forge-azure-devops.md`).
            if is_azure_devops_host(&normalized) {
                return Ok((
                    self.azure_credential_source(&normalized, repository)
                        .await?,
                    Some(normalized),
                    None,
                ));
            }
            // Only hosts named by tea or the Gitea environment qualify.
            if let Some(gitea) = &self.gitea_credentials
                && let Some(source) = gitea.source_for(&normalized).await
            {
                return match source.snapshot().await {
                    Ok(_) => Ok((source, Some(normalized), None)),
                    Err(_) => Err(ForgeHostError::Unavailable(format!(
                        "The Gitea login for {normalized} could not be verified. Check the token for this server (GITEA_SERVER_TOKEN with GITEA_SERVER_URL, GITEA_TOKEN with GITEA_CLI_HOST, or the tea login for {normalized} in `tea login list`), then retry."
                    ))
                    .into()),
                };
            }
            // GitLab hosts are gitlab.com and the host GITLAB_HOST names (never a GitHub host); everything
            // else goes to the GitHub login, whose typed problem is returned as is.
            let gitlab_host = normalized == "gitlab.com"
                || self
                    .cli_credentials
                    .as_ref()
                    .is_some_and(|cli| cli.is_gitlab_host(&normalized));
            if !gitlab_host {
                let (source, snapshot) = self
                    .cli_credential_source_for(&normalized, repository, sweep)
                    .await?;
                return Ok((source, Some(normalized), Some(snapshot)));
            }
            // Require cross-origin redirect refusal and account verification for glab (formerly
            // `apps/forge-helper/src/drivers/gitlab.ts`).
            if let Some(source) = self.router.as_ref().and_then(|router| {
                router.gitlab_cli_source(
                    self.data_dir.clone(),
                    format!("https://{normalized}"),
                    None,
                )
            }) && source.snapshot().await.is_ok()
            {
                return Ok((source, Some(normalized), None));
            }
            return Err(ForgeHostError::Unavailable(format!(
                "No forge credential is configured for {normalized}. Run `glab auth login --hostname {normalized}`, then retry."
            ))
            .into());
        }
        let stored = match store {
            Some(store) => store.find_any().map_err(|_| {
                ForgeHostError::Unavailable("forge credential unavailable".to_owned())
            })?,
            None => None,
        };
        let Some((id, origin)) = stored else {
            // No stored credential: the GitHub login on this host, if there is one.
            return match self
                .cli_credential_source_for("github.com", repository, sweep)
                .await
            {
                Ok((source, snapshot)) => {
                    Ok((source, Some("github.com".to_owned()), Some(snapshot)))
                }
                Err(_) => Err(ForgeHostError::Unavailable(
                    "No forge credential is configured.".to_owned(),
                )
                .into()),
            };
        };
        let Some(store) = store else {
            return Err(ForgeHostError::Unavailable(
                "forge credential store is unavailable".to_owned(),
            )
            .into());
        };
        let authority = url::Url::parse(&origin).ok().and_then(|u| {
            let h = u.host_str()?.to_owned();
            Some(match u.port() {
                Some(p) => format!("{h}:{p}"),
                None => h,
            })
        });
        Ok((
            Arc::new(store.source(id, self.secret_reader.clone())),
            authority,
            None,
        ))
    }

    /// Return the current or sweep login with a source for fresh snapshots. Missing logins
    /// include recovery instructions.
    pub(super) async fn cli_credential_source_for(
        &self,
        host: &str,
        repository: Option<&str>,
        sweep: Option<&ForgeCredentialSweep>,
    ) -> Result<(Arc<dyn CredentialSource>, CredentialSnapshot), SourceFailure> {
        let Some(cli) = &self.cli_credentials else {
            return Err(ForgeHostError::Unavailable(
                "No forge credential is configured for this host.".to_owned(),
            )
            .into());
        };
        let snapshot = match sweep {
            Some(sweep) => sweep.cli_snapshot(cli, host, repository).await,
            None => cli.resolve_for_repository(host, repository).await,
        }
        .map_err(SourceFailure::Cli)?;
        let source = Arc::new(cli.source_for_repository(host, repository));
        Ok((source, snapshot))
    }

    /// Supply live host settings for every CLI credential snapshot.
    pub fn set_github_account_choices_getter(
        &self,
        getter: Arc<dyn Fn() -> HashMap<String, String> + Send + Sync>,
    ) {
        if let Some(cli) = &self.cli_credentials {
            cli.set_choices_getter(getter);
        }
    }

    /// Supply opt-in owner/repo multi-account routes for GitHub CLI credential resolution.
    pub fn set_github_repo_account_routes_getter(
        &self,
        getter: Arc<dyn Fn() -> HashMap<String, String> + Send + Sync>,
    ) {
        if let Some(cli) = &self.cli_credentials {
            cli.set_repo_account_routes_getter(getter);
        }
    }

    /// Probe the organization's Azure login for actionable errors. Each snapshot rereads it.
    pub(super) async fn azure_credential_source(
        &self,
        host: &str,
        repository: Option<&str>,
    ) -> Result<Arc<dyn CredentialSource>, SourceFailure> {
        let Some(azure) = &self.azure_credentials else {
            return Err(ForgeHostError::Unavailable(
                "No forge credential is configured for this host.".to_owned(),
            )
            .into());
        };
        let source = azure
            .source(host, repository)
            .ok_or(SourceFailure::Azure(AzureCredentialProblem::NotApplicable))?;
        azure
            .resolve(host, repository)
            .await
            .map_err(SourceFailure::Azure)?;
        Ok(source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_lock_evicts_released_entries() {
        let dir = tempfile::tempdir().unwrap();
        let forge = ForgeHost::open(dir.path().to_path_buf(), None, None);
        for i in 0..32 {
            drop(forge.repo_lock(dir.path().join(format!("ephemeral-{i}"))));
        }
        let _keep = forge.repo_lock(dir.path().join("live"));
        assert!(forge.repo_locks.lock().unwrap().len() <= 2);
    }
}
