//! PR reads adapted from v1 PullRequestService.ts:1520-1632 and ws.ts:2564.
use super::*;
use crate::forge::PrReadParams;

impl ForgeHost {
    pub(super) async fn pull_request_checkout_info(
        &self,
        cwd: PathBuf,
        reference: goat2_contracts::PullRequestRef,
    ) -> Result<crate::forge::checkout_info::CheckoutInfo, ForgeHostError> {
        let number = reference.number;
        match self
            .pr_read(cwd, reference, PrReadParams::CheckoutInfo)
            .await?
        {
            ForgeRead::CheckoutInfo(info) if info.valid_for(number) => Ok(info),
            _ => Err(ForgeHostError::Failed(
                "unexpected checkout info response".into(),
            )),
        }
    }
    pub(super) async fn pr_read(
        &self,
        cwd: PathBuf,
        reference: goat2_contracts::PullRequestRef,
        params: PrReadParams,
    ) -> Result<ForgeRead, ForgeHostError> {
        self.pr_read_typed(cwd, reference, params)
            .await?
            .map_err(Into::into)
    }
    /// [Self::pr_read] with the forge's own error, for a caller that acts on it.
    pub(super) async fn pr_read_typed(
        &self,
        cwd: PathBuf,
        reference: goat2_contracts::PullRequestRef,
        params: PrReadParams,
    ) -> Result<Result<ForgeRead, ForgeError>, ForgeHostError> {
        if !cwd.is_absolute()
            || reference.host.trim().is_empty()
            || reference.repository.trim().is_empty()
        {
            return Err(ForgeHostError::InvalidRequest(
                "invalid pull request read".into(),
            ));
        }
        let service = self.service.as_ref().ok_or_else(|| {
            ForgeHostError::Disabled("forge service is not configured on this host".into())
        })?;
        let request = PullRequestRef {
            cwd,
            host: reference.host,
            repository: reference.repository,
            number: reference.number,
        };
        let operation = params.operation();
        let result = if service.is_scoped() {
            let (source, _) = self
                .resolve_credential_source(Some(&request.host), Some(request.repository.as_str()))
                .await?;
            service
                .read_pr_scoped(
                    request,
                    params,
                    ExecutionContext {
                        execution: LOCAL_EXECUTION_CONTEXT.into(),
                        operation,
                    },
                    source,
                )
                .await
        } else {
            service.read_pr_fake(request, params).await
        };
        Ok(result)
    }
    pub async fn issue_get(
        &self,
        cwd: PathBuf,
        reference: goat2_contracts::PullRequestRef,
    ) -> Result<goat2_contracts::IssueDetail, ForgeHostError> {
        match self
            .pr_read(cwd, reference.clone(), PrReadParams::Issue)
            .await?
        {
            ForgeRead::Issue(value) if super::issue_validation::valid_issue(&value, &reference) => {
                Ok(*value)
            }
            _ => Err(ForgeHostError::Failed("invalid issue response".into())),
        }
    }
    pub async fn issue_comments(
        &self,
        cwd: PathBuf,
        reference: goat2_contracts::PullRequestRef,
        page: u16,
    ) -> Result<goat2_contracts::IssueCommentPage, ForgeHostError> {
        if page > 15000 {
            return Err(ForgeHostError::InvalidRequest(
                "invalid issue comment page".into(),
            ));
        }
        match self
            .pr_read(cwd, reference.clone(), PrReadParams::IssueComments { page })
            .await?
        {
            ForgeRead::IssueComments(value)
                if super::issue_validation::valid_comments(&value, &reference, page) =>
            {
                Ok(*value)
            }
            _ => Err(ForgeHostError::Failed(
                "invalid issue comments response".into(),
            )),
        }
    }
    pub async fn issue_search(
        &self,
        cwd: PathBuf,
        input: goat2_contracts::IssueSearchInput,
    ) -> Result<goat2_contracts::IssueSearchPage, ForgeHostError> {
        if !cwd.is_absolute()
            || !input.valid_created_since()
            || !(1..=34).contains(&input.page)
            || input.offset.is_some_and(|offset| offset > 29)
            || input.query.encode_utf16().count() > 256
            || input.query.chars().any(char::is_control)
            || input.labels.len() > 10
            || input.labels.iter().any(|s| {
                s.is_empty() || s.encode_utf16().count() > 100 || s.chars().any(char::is_control)
            })
        {
            return Err(ForgeHostError::InvalidRequest(
                "invalid issue search".into(),
            ));
        }
        let remote = self
            .git
            .stdout(
                "resolve origin",
                &cwd,
                &["config", "--local", "--get", "remote.origin.url"],
            )
            .await
            .map_err(|_| ForgeHostError::InvalidRequest("repository origin unavailable".into()))?;
        let (host, repository) = parse_origin(&remote).ok_or_else(|| {
            ForgeHostError::InvalidRequest("repository origin unavailable".into())
        })?;
        if input.created_since.is_some()
            && (!input
                .expected_host
                .as_ref()
                .is_some_and(|expected| expected.eq_ignore_ascii_case(&host))
                || !input
                    .expected_repository
                    .as_ref()
                    .is_some_and(|expected| expected.eq_ignore_ascii_case(&repository)))
        {
            return Err(ForgeHostError::Precondition("Repository changed.".into()));
        }
        // The flight machinery keys reads by a positive number; issue search is repository-scoped,
        // so a fixed sentinel is used only for its internal cache/admission key.
        let reference = goat2_contracts::PullRequestRef {
            host,
            repository,
            number: std::num::NonZeroU32::MIN,
        };
        match self
            .pr_read(
                cwd,
                reference.clone(),
                PrReadParams::IssueSearch {
                    input: input.clone(),
                },
            )
            .await?
        {
            ForgeRead::IssueSearch(value)
                if value.items.len() <= 30
                    && serde_json::to_vec(&value).is_ok_and(|bytes| bytes.len() <= 901_000)
                    && value.has_more == value.next_page.is_some()
                    && match (value.next_page, value.next_offset) {
                        (None, None) => true,
                        (Some(page), Some(offset)) => {
                            page == input.page
                                && usize::from(offset)
                                    == usize::from(input.offset.unwrap_or(0)) + value.items.len()
                                && offset <= 29
                        }
                        (Some(page), None) => page == input.page + 1 && page <= 34,
                        _ => false,
                    }
                    && value.items.iter().all(|item| {
                        let target = goat2_contracts::PullRequestRef {
                            host: reference.host.clone(),
                            repository: reference.repository.clone(),
                            number: item.number,
                        };
                        (input.created_since.is_some() || item.state == input.state)
                            && super::issue_validation::valid_issue_list_item(item, &target)
                    }) =>
            {
                Ok(*value)
            }
            _ => Err(ForgeHostError::Failed(
                "invalid issue search response".into(),
            )),
        }
    }
    pub async fn pull_request_viewed_files(
        &self,
        cwd: PathBuf,
        reference: goat2_contracts::PullRequestRef,
    ) -> Result<goat2_contracts::PullRequestViewedFiles, ForgeHostError> {
        match self
            .pr_read(cwd, reference, PrReadParams::ViewedFiles)
            .await?
        {
            ForgeRead::ViewedFiles(value) => Ok(value),
            _ => Err(ForgeHostError::Failed(
                "unexpected forge viewed files response".into(),
            )),
        }
    }
    pub async fn pull_request_timeline(
        &self,
        cwd: PathBuf,
        reference: goat2_contracts::PullRequestRef,
    ) -> Result<goat2_contracts::PullRequestActivity, ForgeHostError> {
        match self.pr_read(cwd, reference, PrReadParams::Timeline).await? {
            ForgeRead::Timeline(value) => Ok(value),
            _ => Err(ForgeHostError::Failed(
                "unexpected forge timeline response".into(),
            )),
        }
    }
    pub async fn pull_request_deployments(
        &self,
        cwd: PathBuf,
        reference: goat2_contracts::PullRequestRef,
    ) -> Result<goat2_contracts::PullRequestDeployments, ForgeHostError> {
        match self
            .pr_read(cwd, reference, PrReadParams::Deployments)
            .await?
        {
            ForgeRead::Deployments(value) => Ok(*value),
            _ => Err(ForgeHostError::Failed(
                "unexpected deployments response".into(),
            )),
        }
    }
    pub async fn pull_request_workflow_runs(
        &self,
        cwd: PathBuf,
        reference: goat2_contracts::PullRequestRef,
        run_id: Option<u64>,
        include_workflows: bool,
    ) -> Result<goat2_contracts::PullRequestWorkflowRuns, ForgeHostError> {
        match self
            .pr_read(
                cwd,
                reference,
                PrReadParams::WorkflowRuns {
                    run_id,
                    include_workflows,
                },
            )
            .await?
        {
            ForgeRead::WorkflowRuns(value) => Ok(value),
            _ => Err(ForgeHostError::Failed(
                "unexpected workflow runs response".into(),
            )),
        }
    }
    pub async fn pull_request_check_log(
        &self,
        cwd: PathBuf,
        reference: goat2_contracts::PullRequestRef,
        check_url: String,
    ) -> Result<goat2_contracts::PullRequestCheckLog, ForgeHostError> {
        match self
            .pr_read(cwd, reference, PrReadParams::CheckLog { check_url })
            .await?
        {
            ForgeRead::CheckLog(value) => Ok(value),
            _ => Err(ForgeHostError::Failed(
                "unexpected forge check log response".into(),
            )),
        }
    }
    pub async fn pull_request_diff(
        &self,
        cwd: PathBuf,
        args: goat2_contracts::PullRequestDiffArgs,
    ) -> Result<goat2_contracts::PullRequestDiffResult, ForgeHostError> {
        let args: goat2_contracts::PullRequestDiffArgs = serde_json::from_value(
            serde_json::to_value(args)
                .map_err(|_| ForgeHostError::InvalidRequest("invalid diff arguments".into()))?,
        )
        .map_err(|_| ForgeHostError::InvalidRequest("invalid diff arguments".into()))?;
        if !args.options_agree() {
            return Err(ForgeHostError::InvalidRequest(
                "invalid diff arguments".into(),
            ));
        }
        if args.is_batch() {
            return self.pull_request_diff_batch(cwd, args).await;
        }
        // The merge proof is the host's own scan of the page (forge/merge_proof.rs); a report a
        // backend sent along is never passed on.
        let merge_proof = args.merge_proof == Some(true);
        let params = PrReadParams::Diff {
            cursor: args.cursor,
            commit: args.commit,
            path: args.path,
            revision: args.revision.map(|r| (r.base_sha, r.head_sha)),
        };
        match self.pr_read(cwd, args.reference, params).await? {
            ForgeRead::Diff(mut value) => {
                value.merge_proof =
                    merge_proof.then(|| crate::forge::merge_proof::scan_page(&value));
                Ok(value)
            }
            _ => Err(ForgeHostError::Failed(
                "unexpected forge diff response".into(),
            )),
        }
    }
    pub async fn pull_request_diff_file_contents(
        &self,
        cwd: PathBuf,
        args: goat2_contracts::PullRequestDiffFileContentsArgs,
    ) -> Result<goat2_contracts::PullRequestDiffFileContentsResult, ForgeHostError> {
        let args: goat2_contracts::PullRequestDiffFileContentsArgs = serde_json::from_value(
            serde_json::to_value(args)
                .map_err(|_| ForgeHostError::InvalidRequest("invalid file arguments".into()))?,
        )
        .map_err(|_| ForgeHostError::InvalidRequest("invalid file arguments".into()))?;
        let change_type = serde_json::to_value(args.change_type)
            .map_err(|_| ForgeHostError::InvalidRequest("invalid change type".into()))?
            .as_str()
            .ok_or_else(|| ForgeHostError::InvalidRequest("invalid change type".into()))?
            .to_owned();
        let params = PrReadParams::Contents {
            commit: args.commit,
            change_type,
            old_path: args.old_path,
            new_path: args.new_path,
        };
        match self.pr_read(cwd, args.reference, params).await? {
            ForgeRead::DiffFileContents(value) => Ok(value),
            _ => Err(ForgeHostError::Failed(
                "unexpected forge file response".into(),
            )),
        }
    }
    /// The list read bypasses the service's cache and flights. A refresh also makes the provider read
    /// checks and mergeability again.
    pub async fn pull_request_list_refresh(
        &self,
        input: PullRequestListInput,
    ) -> Result<goat2_contracts::PullRequestListResult, PullRequestListError> {
        self.pull_request_list_read(input, true).await
    }
}
