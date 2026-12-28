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
    /// True when this host has a forge service configured and wired (`host_status.forge`,
    /// PART1.md split-feature capability switch).
    pub fn serves_forge(&self) -> bool {
        self.service.is_some()
    }

    /// The folder a call that names its pull request runs from: `cwd` when it is a folder on this
    /// host, else the host's data folder. The host's own forge logins and stored credentials resolve
    /// there without a checkout, as they do for provider status and the glab login.
    pub async fn credential_context_cwd(&self, cwd: &Path) -> PathBuf {
        // The data folder itself is this host's by definition: no disk check for it, so links
        // and watches already moved to the credential context cost nothing on each sweep.
        if cwd == self.data_dir || is_local_folder(cwd).await {
            cwd.to_path_buf()
        } else {
            self.data_dir.clone()
        }
    }

    /// [Self::credential_context_cwd] for a sweep nobody asked for. It also answers the data folder while macOS has not
    /// allowed the external volume of `cwd`: a forge program started there would make macOS ask a person.
    pub async fn background_context_cwd(&self, cwd: &Path) -> PathBuf {
        if goat2_engine_api::external_volume::background_may_read(cwd) {
            self.credential_context_cwd(cwd).await
        } else {
            self.data_dir.clone()
        }
    }

    /// True when headless PR discovery may call `pr_driver` (true whenever a forge service is
    /// configured or a test injected an explicit PR driver; false on isolated default test hosts
    /// so unit tests never spawn ambient `gh`).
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

    /// GitHub App sign-in for this host (Settings frame `forge_github_app`; lane F's lookup order
    /// may use [GithubAppCredentials::source_for_host]). None only when the credential store is
    /// unavailable or a test config leaves it off.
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

    /// Advance the host-wide PR refresh epoch and notify `subscribe_pull_request_refreshes`
    /// subscribers (v1 `PullRequestService.subscribeRefreshes`). Uses `send_modify` so updates
    /// are strictly serialized and retained even when zero receivers are currently subscribed.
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

    /// Cleanly drain and retire the lazy forge-helper child process (if ever started) and every
    /// native forge backend.
    pub async fn shutdown(&self) {
        if let Some(router) = &self.router {
            router.shutdown().await;
        }
    }

    /// The publish journal's pending stage, for git_status (lane right panel row 19).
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
        locks
            .entry(common_dir)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .clone()
    }

    /// The per-repository write lock, for tests that check a cancelled write still holds it.
    #[cfg(all(test, unix))]
    pub(crate) fn repo_lock_for_tests(&self, key: PathBuf) -> Arc<tokio::sync::Mutex<()>> {
        self.repo_lock(key)
    }

    /// Resolve a credential source for a scoped `ForgeService` request: the stored credential for
    /// the host, else the user's GitHub login (GH_TOKEN / `gh auth token`, cli_credentials.rs).
    pub(super) async fn resolve_credential_source(
        &self,
        host: Option<&str>,
        repository: Option<&str>,
    ) -> Result<(Arc<dyn CredentialSource>, Option<String>), ForgeHostError> {
        self.resolve_credential_source_typed(host, repository)
            .await
            .map_err(source_error)
    }

    /// The credential source for `(host, repository)` and the snapshot to use now. A CLI login is
    /// read once: the snapshot its resolution read (or `sweep` holds) is the one returned.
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

    /// The selected source, its authority, and the snapshot when selecting it already read a CLI
    /// login.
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
            // Azure DevOps Services hosts: the Azure login only (docs/design/forge-azure-devops.md);
            // the organization comes from the PR repository and is checked before any child runs.
            if is_azure_devops_host(&normalized) {
                return Ok((
                    self.azure_credential_source(&normalized, repository)
                        .await?,
                    Some(normalized),
                    None,
                ));
            }
            // A host the user's tea login or Gitea environment names (gitea_credentials.rs). Other
            // hosts get None here and keep every step below unchanged.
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
            // The glab login through the side that serves GitLab (the forge helper by default, which
            // proves the glab binary refuses cross-origin redirects and checks the account before any
            // token is used: apps/forge-helper/src/drivers/gitlab.ts).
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

    /// The user's CLI login for `(host, repository)`: one snapshot, read now (or held by `sweep`),
    /// which also reports a missing login with what to run, and the source that reads the login
    /// again for every later snapshot.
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

    /// The user's Azure login for 'host' and the organization 'repository' names. One snapshot is
    /// read first only to report a missing login with what to run; the returned source reads the
    /// login again for every snapshot.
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
