//! Forge provider probes and pull request list, activity and detail reads.

use super::*;

impl ForgeHost {
    /// Probe forge providers through `ForgeService` (scoped or fake).
    pub async fn forge_providers(
        &self,
        cwd: Option<PathBuf>,
    ) -> Result<Vec<ForgeProviderStatus>, ForgeHostError> {
        let Some(service) = &self.service else {
            return Err(ForgeHostError::Disabled(
                "forge service is not configured on this host".to_owned(),
            ));
        };
        let target_cwd = cwd.unwrap_or_else(|| self.data_dir.clone());
        let mut gh_accounts = Vec::new();
        if let Some(cli) = &self.cli_credentials {
            for host in cli.known_hosts().await {
                if let Ok(accounts) = cli.list_accounts(&host).await {
                    gh_accounts.extend(accounts);
                }
            }
        }
        let read = if service.is_scoped() {
            let (source, authority) = match self.resolve_credential_source(None, None).await {
                Ok(source) => source,
                Err(ForgeHostError::Unavailable(message))
                    if message == "No forge credential is configured." =>
                {
                    let account = Box::pin(self.pr_driver.publish_account(&target_cwd))
                        .await
                        .ok();
                    let auth = goat2_contracts::ProviderAuth {
                        status: if account.is_some() {
                            goat2_contracts::ForgeAuthStatus::Authenticated
                        } else {
                            goat2_contracts::ForgeAuthStatus::KnownUnknown
                        },
                        account,
                        host: Some("github.com".into()),
                        detail: None,
                        accounts: None,
                    };
                    return Ok(vec![ForgeProviderStatus {
                        kind: "github".into(), label: "GitHub".into(), executable: Some("gh".into()),
                        status: if auth.account.is_some() { goat2_contracts::ForgeDiscoveryStatus::Available } else { goat2_contracts::ForgeDiscoveryStatus::Unknown("unknown".into()) },
                        version: None, install_hint: "Install and authenticate GitHub CLI.".into(),
                        detail: Some("Other forge provider status is unavailable because no forge credential is configured.".into()),
                        auth: goat2_contracts::ProviderAuth { status: goat2_contracts::ForgeAuthStatus::KnownUnknown, account: None, host: None, detail: None, accounts: Some(gh_accounts) },
                        publish_auth: Some(auth),
                        token_diagnostics: None,
                    }]);
                }
                Err(error) => return Err(error),
            };
            let host = match authority {
                Some(h) => h,
                None => {
                    // Derive host from the credential snapshot's origin so request_matches_origin succeeds.
                    let snap = source.snapshot().await.map_err(|_| {
                        ForgeHostError::Unavailable("forge credential unavailable".to_owned())
                    })?;
                    url::Url::parse(snap.identity().origin())
                        .ok()
                        .and_then(|u| {
                            let h = u.host_str()?.to_owned();
                            Some(match u.port() {
                                Some(p) => format!("{h}:{p}"),
                                None => h,
                            })
                        })
                        .ok_or_else(|| {
                            ForgeHostError::Unavailable("forge credential unavailable".to_owned())
                        })?
                }
            };
            let request = PullRequestRef {
                cwd: target_cwd.clone(),
                host,
                repository: "status/status".to_owned(),
                number: NonZeroU32::MIN,
            };
            service
                .read_fresh_scoped(
                    request,
                    ExecutionContext {
                        execution: LOCAL_EXECUTION_CONTEXT.to_owned(),
                        operation: ForgeOperation::ProviderStatus,
                    },
                    source,
                )
                .await
        } else {
            let request = PullRequestRef {
                cwd: target_cwd.clone(),
                host: "status.local".to_owned(),
                repository: "status/status".to_owned(),
                number: NonZeroU32::MIN,
            };
            service
                .read_fresh(request, ForgeOperation::ProviderStatus)
                .await
        };
        match read {
            Ok(ForgeRead::Providers(list)) => {
                let mut providers: Vec<ForgeProviderStatus> =
                    list.into_iter().map(Into::into).collect();
                if let Some(github) = providers
                    .iter_mut()
                    .find(|provider| provider.kind == "github")
                {
                    github.auth.accounts = Some(gh_accounts);
                    let account = Box::pin(self.pr_driver.publish_account(&target_cwd))
                        .await
                        .ok();
                    github.publish_auth = Some(goat2_contracts::ProviderAuth {
                        status: if account.is_some() {
                            goat2_contracts::ForgeAuthStatus::Authenticated
                        } else {
                            goat2_contracts::ForgeAuthStatus::KnownUnknown
                        },
                        account,
                        host: Some("github.com".into()),
                        detail: None,
                        accounts: None,
                    });
                }
                Ok(providers)
            }
            Ok(_) => Err(ForgeHostError::Failed(
                "unexpected forge provider response".to_owned(),
            )),
            Err(err) => Err(err.into()),
        }
    }

    pub async fn pull_request_list(
        &self,
        input: PullRequestListInput,
    ) -> Result<goat2_contracts::PullRequestListResult, PullRequestListError> {
        self.pull_request_list_read(input, false).await
    }

    pub(in crate::forge) async fn pull_request_list_read(
        &self,
        input: PullRequestListInput,
        refresh: bool,
    ) -> Result<goat2_contracts::PullRequestListResult, PullRequestListError> {
        let PullRequestListInput {
            cwd,
            host,
            repository,
            query,
            author,
            draft,
            review,
            checks,
            labels,
            state,
            involvement,
            limit,
            cursor,
        } = input;
        let (host, repository) = match (host, repository) {
            (Some(host), Some(repository)) => (host, repository),
            (None, None) => {
                let remote = self
                    .git
                    .stdout(
                        "resolve origin",
                        &cwd,
                        &["config", "--local", "--get", "remote.origin.url"],
                    )
                    .await
                    .map_err(|err| {
                        if err.reason == GitFailureReason::NonZeroExit && err.exit_code == Some(1) {
                            ForgeError::NoRepository
                        } else {
                            ForgeError::Transport
                        }
                    })?;
                parse_origin(&remote).ok_or(ForgeError::NoRepository)?
            }
            _ => return Err(ForgeError::BadRequest.into()),
        };
        let service = self.service.as_ref().ok_or(ForgeError::Unavailable)?;
        let (source, _) = self
            .resolve_credential_source_typed(Some(&host), Some(repository.as_str()))
            .await
            .map_err(|error| {
                match error {
                    SourceFailure::Cli(
                        problem @ CliCredentialProblem::ChosenAccountUnavailable { .. },
                    ) => return PullRequestListError::ChosenAccount(problem.message()),
                    SourceFailure::Host(ForgeHostError::Unavailable(message))
                        if message == "forge credential unavailable"
                            || message == "forge credential store is unavailable" =>
                    {
                        ForgeError::Unavailable
                    }
                    SourceFailure::Host(_) => ForgeError::Unauthenticated,
                    SourceFailure::Cli(CliCredentialProblem::InvalidHost) => ForgeError::BadRequest,
                    SourceFailure::Cli(
                        CliCredentialProblem::GhMissing { .. }
                        | CliCredentialProblem::NotSignedIn { .. }
                        | CliCredentialProblem::Rejected { .. },
                    ) => ForgeError::Unauthenticated,
                    SourceFailure::Cli(CliCredentialProblem::Unreachable { .. }) => {
                        ForgeError::Transport
                    }
                    SourceFailure::Cli(
                        CliCredentialProblem::Failed { .. } | CliCredentialProblem::Fenced { .. },
                    ) => ForgeError::Unavailable,
                    SourceFailure::Azure(
                        AzureCredentialProblem::NotApplicable
                        | AzureCredentialProblem::AzMissing { .. }
                        | AzureCredentialProblem::NotSignedIn { .. }
                        | AzureCredentialProblem::Rejected { .. },
                    ) => ForgeError::Unauthenticated,
                    SourceFailure::Azure(AzureCredentialProblem::Unreachable { .. }) => {
                        ForgeError::Transport
                    }
                    SourceFailure::Azure(
                        AzureCredentialProblem::Failed { .. }
                        | AzureCredentialProblem::Fenced { .. },
                    ) => ForgeError::Unavailable,
                }
                .into()
            })?;
        let request = PullRequestListRef {
            cwd,
            host,
            repository,
            query,
            author,
            draft,
            review,
            checks,
            labels,
            state,
            involvement,
            limit,
            cursor,
            refresh,
        };
        match service
            .read_list_scoped(
                request,
                ExecutionContext {
                    execution: LOCAL_EXECUTION_CONTEXT.into(),
                    operation: ForgeOperation::PullRequestList,
                },
                source,
            )
            .await?
        {
            ForgeRead::List(page) => Ok(page),
            _ => Err(ForgeError::Transport.into()),
        }
    }

    /// Read one PR summary or full detail + checks through `ForgeService` (scoped or fake).
    pub async fn pull_request_activity(
        &self,
        cwd: PathBuf,
        pr: goat2_contracts::PullRequestRef,
    ) -> Result<crate::forge::protocol::PullRequestActivity, ForgeHostError> {
        if !cwd.is_absolute() {
            return Err(ForgeHostError::InvalidRequest(
                "cwd must be an absolute path.".to_owned(),
            ));
        }
        let service = self.service.as_ref().ok_or_else(|| {
            ForgeHostError::Disabled("forge service is not configured on this host".to_owned())
        })?;
        let request = PullRequestRef {
            cwd,
            host: pr.host,
            repository: pr.repository,
            number: pr.number,
        };
        let operation = ForgeOperation::PullRequestActivity;
        let read = if service.is_scoped() {
            let mut attempt = 0u8;
            loop {
                let (source, _) = self
                    .resolve_credential_source(
                        Some(&request.host),
                        Some(request.repository.as_str()),
                    )
                    .await?;
                let res = service
                    .read_fresh_scoped(
                        request.clone(),
                        ExecutionContext {
                            execution: LOCAL_EXECUTION_CONTEXT.to_owned(),
                            operation,
                        },
                        source,
                    )
                    .await;
                if matches!(res, Err(ForgeError::Invalidated)) && attempt == 0 {
                    attempt = 1;
                    continue;
                }
                break res;
            }
        } else {
            service.read_fresh(request, operation).await
        };
        match read {
            Ok(ForgeRead::Activity(activity)) => Ok(activity),
            Ok(_) => Err(ForgeHostError::Failed(
                "unexpected forge activity response".to_owned(),
            )),
            Err(err) => Err(err.into()),
        }
    }

    /// Read one PR summary or full detail + checks through `ForgeService` (scoped or fake).
    pub async fn pull_request_get(
        &self,
        cwd: PathBuf,
        pr: goat2_contracts::PullRequestRef,
        include_detail: bool,
        refresh: bool,
    ) -> Result<(PullRequestSummary, Option<PullRequestDetail>), ForgeHostError> {
        if !cwd.is_absolute() {
            return Err(ForgeHostError::InvalidRequest(
                "cwd must be an absolute path.".to_owned(),
            ));
        }
        let Some(service) = &self.service else {
            return Err(ForgeHostError::Disabled(
                "forge service is not configured on this host".to_owned(),
            ));
        };
        let request = PullRequestRef {
            cwd,
            host: pr.host,
            repository: pr.repository,
            number: pr.number,
        };
        if service.is_scoped() {
            let operation = if include_detail {
                ForgeOperation::PullRequestDetail
            } else {
                ForgeOperation::PullRequestSummary
            };
            let ctx = ExecutionContext {
                execution: LOCAL_EXECUTION_CONTEXT.to_owned(),
                operation,
            };
            if refresh {
                service.evict_cache(&request);
                let mut attempt = 0u8;
                let read = loop {
                    let (source, _) = self
                        .resolve_credential_source(
                            Some(&request.host),
                            Some(request.repository.as_str()),
                        )
                        .await?;
                    let res = service
                        .read_fresh_scoped(request.clone(), ctx.clone(), source)
                        .await;
                    if matches!(res, Err(ForgeError::Invalidated)) && attempt == 0 {
                        attempt = 1;
                        continue;
                    }
                    break res;
                };
                match read {
                    Ok(ForgeRead::Detail(d)) => {
                        let detail: PullRequestDetail = d.into();
                        let summary = detail.summary.clone();
                        Ok((summary, Some(detail)))
                    }
                    Ok(ForgeRead::DetailWithAssignees(d)) => {
                        let detail: PullRequestDetail = (*d).into();
                        let summary = detail.summary.clone();
                        Ok((summary, Some(detail)))
                    }
                    Ok(ForgeRead::Summary(s)) => Ok((s, None)),
                    Ok(_) => Err(ForgeHostError::Failed(
                        "unexpected forge response".to_owned(),
                    )),
                    Err(err) => Err(err.into()),
                }
            } else {
                let (source, _) = self
                    .resolve_credential_source(
                        Some(&request.host),
                        Some(request.repository.as_str()),
                    )
                    .await?;
                let id = service.open_scoped_surface(request, ctx, source)?;
                let res = if include_detail {
                    service.read_contract_detail(id).await.map(|detail| {
                        let summary = detail.summary.clone();
                        (summary, Some(detail))
                    })
                } else {
                    service.read(id).await.map(|s| (s, None))
                };
                service.close_surface(id);
                res.map_err(Into::into)
            }
        } else if include_detail {
            let detail: PullRequestDetail = if refresh {
                service.evict_cache(&request);
                match service
                    .read_fresh(request.clone(), ForgeOperation::PullRequestDetail)
                    .await
                {
                    Ok(ForgeRead::Detail(d)) => d.into(),
                    Ok(ForgeRead::DetailWithAssignees(d)) => (*d).into(),
                    Ok(_) => {
                        return Err(ForgeHostError::Failed(
                            "unexpected forge detail response".to_owned(),
                        ));
                    }
                    Err(err) => return Err(err.into()),
                }
            } else {
                let lease = self.open_pr_surface(request).await?;
                lease.read_detail().await?
            };
            let summary = detail.summary.clone();
            Ok((summary, Some(detail)))
        } else {
            let summary = if refresh {
                service.evict_cache(&request);
                match service
                    .read_fresh(request, ForgeOperation::PullRequestSummary)
                    .await
                {
                    Ok(ForgeRead::Summary(s)) => s,
                    Ok(_) => {
                        return Err(ForgeHostError::Failed(
                            "unexpected forge summary response".to_owned(),
                        ));
                    }
                    Err(err) => return Err(err.into()),
                }
            } else {
                let id = service.open_surface(request);
                let res = service.read(id).await;
                service.close_surface(id);
                res?
            };
            Ok((summary, None))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::protocol::PullRequestDetail as ProtoDetail;
    use crate::forge::{ForgeBackend, ForgeBackendError, ForgeService};
    use futures_util::poll;
    use std::num::NonZeroU32;
    use tokio::sync::Semaphore;

    struct GatedBackend(Arc<Semaphore>);
    #[async_trait::async_trait]
    impl ForgeBackend for GatedBackend {
        async fn read_pull_request(
            &self,
            r: &PullRequestRef,
        ) -> Result<PullRequestSummary, ForgeBackendError> {
            Ok(summary(r, "summary-ok"))
        }
        async fn read_detail(&self, r: &PullRequestRef) -> Result<ProtoDetail, ForgeBackendError> {
            let _ = self.0.acquire().await.unwrap();
            Ok(crate::forge::tests::empty_detail(summary(r, "detail-ok")))
        }
    }
    fn summary(r: &PullRequestRef, title: &str) -> PullRequestSummary {
        serde_json::from_value(serde_json::json!({
            "host": r.host, "repository": r.repository, "number": r.number, "title": title,
            "url": "https://github.com/o/r/pull/42", "state": "open", "headBranch": "h",
            "baseBranch": "b", "isDraft": false, "syncedAt": "2026-11-29T00:00:00Z"
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn refresh_read_does_not_invalidate_concurrent_in_flight_pr_detail_read() {
        let dir = tempfile::tempdir().unwrap();
        let gate = Arc::new(Semaphore::new(0));
        let svc = ForgeService::new(Arc::new(GatedBackend(gate.clone())));
        let forge = ForgeHost::open(
            dir.path().to_path_buf(),
            Some(ForgeHostConfig {
                service: Some(svc),
                ..Default::default()
            }),
            None,
        );
        let pr = goat2_contracts::PullRequestRef {
            host: "github.com".into(),
            repository: "owner/repo".into(),
            number: NonZeroU32::new(42).unwrap(),
        };
        let mut detail_fut =
            Box::pin(forge.pull_request_get(dir.path().to_path_buf(), pr.clone(), true, true));
        assert!(poll!(detail_fut.as_mut()).is_pending());
        let (s, d) = forge
            .pull_request_get(dir.path().to_path_buf(), pr, false, true)
            .await
            .unwrap();
        assert_eq!((s.title.as_str(), d.is_none()), ("summary-ok", true));
        gate.add_permits(1);
        let (ds, dd) = detail_fut
            .await
            .expect("in-flight detail must not be invalidated");
        assert_eq!((ds.title.as_str(), dd.is_some()), ("detail-ok", true));
    }
}
