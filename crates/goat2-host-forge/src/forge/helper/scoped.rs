//! ScopedForgeBackend dispatch: every helper call admitted under an execution context and fence.

use super::*;

impl ScopedForgeBackend for HelperBackend {
    fn quota_report(&self) -> Vec<QuotaReport> {
        HelperBackend::quota_report(self)
    }
    fn dispatch_quota_spend(
        &self,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        // Counts live in the running helper only: a stopped one has none, so never start it, and
        // the request belongs to the generation checked here (see the send below).
        if identity.provider() != "github" || identity.is_gitlab_cli() {
            return Err(Box::new(ForgeError::Unavailable));
        }
        let checked = self
            .inner
            .ready_generation()
            .ok_or(ForgeError::Unavailable)?;
        let mut credential = json!({"provider": identity.provider(), "origin": identity.origin(), "account": identity.account(), "sourceFingerprint": identity.source_fingerprint()});
        credential["value"] = json!(value.ok_or(ForgeError::Unavailable)?.expose());
        if let Some((id, generation)) = identity.configured() {
            if generation > MAX_ID {
                return Err(Box::new(ForgeError::Unavailable));
            }
            credential["credentialId"] = json!(id.as_str());
            credential["generation"] = json!(generation);
        }
        let id = next_id()?;
        let frame = PreparedFrame {
            id,
            bytes: encode(id, "quota.spend", json!({"credential": credential}))?,
            fence: Some(fence),
            identity: Some(identity.clone()),
        };
        let inner = self.inner.clone();
        let deadline = tokio::time::Instant::now() + inner.config.timeout;
        Ok(async move {
            let result = tokio::time::timeout_at(deadline, async {
                // A helper that stopped or was replaced since the check has other counts (or
                // none): say unavailable rather than ask, or start, another one.
                if !inner
                    .ready_generation()
                    .is_some_and(|current| Arc::ptr_eq(&current, &checked))
                {
                    return Err(ForgeError::Unavailable);
                }
                let frame = inner.restore_frame(&checked, frame)?;
                checked.call_prepared(frame, false, deadline).await
            })
            .await
            .unwrap_or(Err(ForgeError::Timeout));
            result.map_err(|error| Box::new(error) as ForgeBackendError)
        }
        .boxed())
    }
    fn dispatch_pr_read(
        &self,
        request: &PullRequestRef,
        params: &crate::forge::PrReadParams,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        pr_reads::dispatch(self, request, params, context, identity, value, fence)
    }
    fn dispatch_repository_parent(
        &self,
        request: &crate::forge::RepositoryRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        repository::dispatch(self, request, context, identity, value, fence)
    }
    fn dispatch_list(
        &self,
        request: &PullRequestListRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        use sha2::{Digest, Sha256};
        let cwd = request
            .cwd
            .to_str()
            .filter(|s| !s.is_empty())
            .ok_or(ForgeError::Transport)?;
        let fingerprint = identity.source_fingerprint();
        let scope_bytes = serde_json::to_vec(&json!([
            context.execution,
            request.host.to_ascii_lowercase(),
            request.repository.to_ascii_lowercase(),
            identity.provider(),
            identity.origin(),
            identity.account(),
            fingerprint,
            identity
                .configured()
                .map(|(id, generation)| (id.as_str(), generation))
        ]))
        .map_err(|_| ForgeError::Transport)?;
        let scope_id = format!("{:x}", Sha256::digest(scope_bytes));
        let mut scope = vec![
            json!(&scope_id),
            json!(request.query.as_deref().unwrap_or("")),
            json!(request.state),
            json!(request.involvement),
        ];
        if request.author.is_some()
            || request.draft.is_some()
            || request.review.is_some()
            || request.checks.is_some()
            || request.labels.is_some()
        {
            scope.extend([json!(request.author), json!(request.draft)]);
        }
        if request.review.is_some() || request.checks.is_some() || request.labels.is_some() {
            scope.extend([
                json!(request.review),
                json!(request.checks),
                json!(request.labels),
            ]);
        }
        let scope_hash = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&scope).map_err(|_| ForgeError::Transport)?)
        );
        if request
            .cursor
            .as_ref()
            .is_some_and(|cursor| cursor.scope_hash != scope_hash)
        {
            return Err(Box::new(ForgeError::BadRequest));
        }
        let mut credential = json!({"provider":identity.provider(),"origin":identity.origin(),"account":identity.account(),"sourceFingerprint":identity.source_fingerprint()});
        if identity.is_gitlab_cli() {
            return Err(Box::new(ForgeError::Unavailable));
        }
        credential["value"] = json!(value.ok_or(ForgeError::Unauthenticated)?.expose());
        if let Some(kind) = identity.secret_kind() {
            credential["secretKind"] =
                serde_json::to_value(kind).map_err(|_| ForgeError::Transport)?;
        }
        if let Some((id, generation)) = identity.configured() {
            if generation > MAX_ID {
                return Err(Box::new(ForgeError::Unavailable));
            }
            credential["credentialId"] = json!(id.as_str());
            credential["generation"] = json!(generation);
        }
        let mut params = json!({"cwd":cwd,"host":request.host,"repository":request.repository,"scopeId":scope_id,"state":request.state,"involvement":request.involvement,"limit":request.limit,"credential":credential});
        if let Some(query) = &request.query {
            params["query"] = json!(query);
        }
        if let Some(author) = &request.author {
            params["author"] = json!(author);
        }
        if let Some(draft) = request.draft {
            params["draft"] = json!(draft);
        }
        if let Some(review) = &request.review {
            params["review"] = json!(review);
        }
        if let Some(checks) = &request.checks {
            params["checks"] = json!(checks);
        }
        if let Some(labels) = &request.labels {
            params["labels"] = json!(labels);
        }
        if let Some(cursor) = &request.cursor {
            params["cursor"] = json!(cursor);
        }
        let id = next_id()?;
        let frame = PreparedFrame {
            id,
            bytes: encode(id, "pr.list", params)?,
            fence: Some(fence),
            identity: Some(identity.clone()),
        };
        let inner = self.inner.clone();
        let request = request.clone();
        let is_github = identity.provider() == "github";
        let deadline = tokio::time::Instant::now() + inner.config.timeout;
        Ok(async move {
            let result = tokio::time::timeout_at(deadline, async {
                let generation = inner.ready(deadline).await?;
                let frame = inner.restore_frame(&generation, frame)?;
                let value = generation.call_prepared(frame, false, deadline).await?;
                let validate = || -> Result<ForgeRead, ForgeError> {
                    let page: goat2_contracts::PullRequestListResult =
                        serde_json::from_value(value.clone()).map_err(|_| ForgeError::Transport)?;
                    if page.scope_id != scope_id
                        || page.host != request.host
                        || page.repository != request.repository
                        || page.items.len() > usize::from(request.limit)
                        || page.server_filtered_fields.as_ref().is_some_and(|fields| {
                            let mut seen = std::collections::HashSet::new();
                            !is_github
                                || fields.is_empty()
                                || fields.len() > 3
                                || fields.iter().any(|field| {
                                    !seen.insert(field)
                                        || match field.as_str() {
                                            "review" => request.review.is_none(),
                                            "checks" => request.checks.is_none(),
                                            "labels" => request.labels.is_none(),
                                            _ => true,
                                        }
                                })
                        })
                        || page.next_cursor.as_ref().is_some_and(|c| {
                            c.scope_hash != scope_hash
                                || !goat2_contracts::serde_util::is_rfc3339(&c.updated_before)
                                || c.seen_at
                                    .as_ref()
                                    .is_some_and(|seen| seen.len() > 128 || seen.contains(&0))
                                || c.resume_after
                                    .as_ref()
                                    .is_some_and(|s| s.is_empty() || s.len() > 4096)
                        })
                    {
                        return Err(ForgeError::Transport);
                    }
                    for item in value["items"].as_array().ok_or(ForgeError::Transport)? {
                        let number = item["number"]
                            .as_u64()
                            .and_then(|n| u32::try_from(n).ok())
                            .and_then(std::num::NonZeroU32::new)
                            .ok_or(ForgeError::Transport)?;
                        validate_summary(
                            item.clone(),
                            &PullRequestRef {
                                cwd: request.cwd.clone(),
                                host: request.host.clone(),
                                repository: request.repository.clone(),
                                number,
                            },
                        )?;
                    }
                    Ok(ForgeRead::List(page))
                };
                let result = validate();
                if result.is_err() {
                    generation.retire(ForgeError::Transport);
                }
                result
            })
            .await
            .unwrap_or(Err(ForgeError::Timeout));
            result.map_err(|error| Box::new(error) as ForgeBackendError)
        }
        .boxed())
    }
    fn dispatch_search(
        &self,
        request: &crate::forge::PullRequestSearchRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        pr_search::dispatch(self, request, context, identity, value, fence)
    }
    fn dispatch(
        &self,
        _request: &PullRequestRef,
        _context: &ExecutionContext,
        _identity: &CredentialIdentity,
        _value: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>
    {
        Err(Box::new(ForgeError::Unavailable))
    }

    fn dispatch_pr_write(
        &self,
        request: &PullRequestRef,
        method: &str,
        input: &Value,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        if !matches!(
            method,
            "issue.capabilities"
                | "issue.candidates"
                | "issue.create"
                | "issue.comment"
                | "issue.update"
                | "issue.state"
                | "pr.capabilities"
                | "pr.routing_identity"
                | "pr.merge_hold"
                | "pr.run_action"
                | "pr.update"
                | "pr.comment"
                | "pr.update_comment"
                | "pr.submit_review"
                | "pr.reply_thread"
                | "pr.set_thread_resolution"
                | "pr.set_reaction"
                | "pr.set_file_viewed"
                | "pr.reviewer_candidates"
                | "pr.request_reviewers"
                | "pr.label_candidates"
                | "pr.base_candidates"
                | "pr.set_labels"
                | "pr.assignee_candidates"
                | "pr.set_assignees"
                | "pr.milestone_candidates"
                | "pr.set_milestone"
                | "pr.watch_fingerprints"
        ) {
            return Err(Box::new(ForgeError::BadRequest));
        }
        let cwd = request
            .cwd
            .to_str()
            .filter(|s| !s.is_empty())
            .ok_or(ForgeError::Transport)?;
        let mut credential = json!({"provider": identity.provider(), "origin": identity.origin(), "account": identity.account(), "sourceFingerprint": identity.source_fingerprint()});
        if identity.is_gitlab_cli() {
            if value.is_some() {
                return Err(Box::new(ForgeError::Unavailable));
            }
            credential["source"] = json!("glab-cli");
        } else {
            credential["value"] = json!(value.ok_or(ForgeError::Unavailable)?.expose());
        }
        if let Some(kind) = identity.secret_kind() {
            credential["secretKind"] =
                serde_json::to_value(kind).map_err(|_| ForgeError::Transport)?;
        }
        if let Some((id, generation)) = identity.configured() {
            if generation > MAX_ID {
                return Err(Box::new(ForgeError::Unavailable));
            }
            credential["credentialId"] = json!(id.as_str());
            credential["generation"] = json!(generation);
        }
        let mut params = input.as_object().cloned().ok_or(ForgeError::BadRequest)?;
        for key in [
            "cwd",
            "host",
            "repository",
            "number",
            "credential",
            "pauses",
        ] {
            if params.contains_key(key) {
                return Err(Box::new(ForgeError::BadRequest));
            }
        }
        params.insert("cwd".into(), json!(cwd));
        params.insert("host".into(), json!(request.host));
        params.insert("repository".into(), json!(request.repository));
        params.insert("number".into(), json!(request.number.get()));
        params.insert("credential".into(), credential);
        let id = next_id()?;
        let bytes = encode(id, method, Value::Object(params))?;
        let frame = PreparedFrame {
            id,
            bytes,
            fence: Some(fence),
            identity: Some(identity.clone()),
        };
        let inner = self.inner.clone();
        let deadline = tokio::time::Instant::now() + inner.config.timeout;
        Ok(async move {
            let result = tokio::time::timeout_at(deadline, async {
                let generation = inner.ready(deadline).await?;
                let frame = inner.restore_frame(&generation, frame)?;
                generation.call_prepared(frame, false, deadline).await
            })
            .await
            .unwrap_or(Err(ForgeError::Timeout));
            result.map_err(|error| Box::new(error) as ForgeBackendError)
        }
        .boxed())
    }

    fn dispatch_operation(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        let cwd = request
            .cwd
            .to_str()
            .filter(|s| !s.is_empty())
            .ok_or(ForgeError::Transport)?;
        let mut credential = json!({
            "provider": identity.provider(), "origin": identity.origin(), "account": identity.account(),
            "sourceFingerprint": identity.source_fingerprint()
        });
        if identity.is_gitlab_cli() {
            if value.is_some() {
                return Err(Box::new(ForgeError::Unavailable));
            }
            credential["source"] = json!("glab-cli");
        } else {
            credential["value"] = json!(value.ok_or(ForgeError::Unavailable)?.expose());
        }
        if let Some(kind) = identity.secret_kind() {
            credential["secretKind"] =
                serde_json::to_value(kind).map_err(|_| ForgeError::Transport)?;
        }
        if let Some((id, generation)) = identity.configured() {
            if generation > MAX_ID {
                return Err(Box::new(ForgeError::Unavailable));
            }
            credential["credentialId"] = json!(id.as_str());
            credential["generation"] = json!(generation);
        }
        let (method, params) = match context.operation {
            ForgeOperation::PullRequestSummary => (
                "pr.get",
                json!({"cwd":cwd, "host":request.host, "repository":request.repository, "number":request.number.get(), "credential":credential}),
            ),
            ForgeOperation::PullRequestDetail => (
                "pr.detail",
                json!({"cwd":cwd, "host":request.host, "repository":request.repository, "number":request.number.get(), "credential":credential}),
            ),
            ForgeOperation::PullRequestActivity => (
                "pr.activity",
                json!({"cwd":cwd, "host":request.host, "repository":request.repository, "number":request.number.get(), "credential":credential}),
            ),
            ForgeOperation::ProviderStatus => (
                "forge.providers",
                json!({"cwd":cwd, "credential":credential}),
            ),
            ForgeOperation::RepositoryParent
            | ForgeOperation::PullRequestList
            | ForgeOperation::PullRequestSearch
            | ForgeOperation::IssueGet
            | ForgeOperation::IssueComments
            | ForgeOperation::IssueSearch
            | ForgeOperation::PullRequestCheckoutInfo
            | ForgeOperation::PullRequestTimeline
            | ForgeOperation::PullRequestWorkflowRuns
            | ForgeOperation::PullRequestDeployments
            | ForgeOperation::PullRequestViewedFiles
            | ForgeOperation::PullRequestCheckLog
            | ForgeOperation::PullRequestDiff
            | ForgeOperation::PullRequestDiffFileContents => {
                return Err(Box::new(ForgeError::Unavailable));
            }
        };
        // This serialization runs synchronously inside CredentialSnapshot::if_current.
        let id = next_id()?;
        let bytes = encode(id, method, params)?;
        let frame = PreparedFrame {
            id,
            bytes,
            fence: Some(fence),
            identity: Some(identity.clone()),
        };
        let inner = self.inner.clone();
        let request = request.clone();
        let operation = context.operation;
        let deadline = tokio::time::Instant::now() + inner.config.timeout;
        Ok(async move {
            let result = tokio::time::timeout_at(deadline, async {
                let generation = inner.ready(deadline).await?;
                let frame = inner.restore_frame(&generation, frame)?;
                let value = generation.call_prepared(frame, false, deadline).await?;
                let result = match operation {
                    ForgeOperation::PullRequestSummary => {
                        validate_summary(value, &request).map(ForgeRead::Summary)
                    }
                    ForgeOperation::PullRequestDetail => {
                        validate_detail(value, &request).map(|detail| {
                            if detail.assignees.is_some()
                                || detail.milestone.is_some()
                                || detail.required_contexts.is_some()
                                || detail.required_policy.is_some()
                            {
                                ForgeRead::DetailWithAssignees(Box::new(detail))
                            } else {
                                ForgeRead::Detail(detail.detail)
                            }
                        })
                    }
                    ForgeOperation::PullRequestActivity => {
                        validate_activity(value).map(ForgeRead::Activity)
                    }
                    ForgeOperation::ProviderStatus => {
                        validate_providers(value).map(ForgeRead::Providers)
                    }
                    ForgeOperation::RepositoryParent
                    | ForgeOperation::PullRequestList
                    | ForgeOperation::PullRequestSearch
                    | ForgeOperation::IssueGet
                    | ForgeOperation::IssueComments
                    | ForgeOperation::IssueSearch
                    | ForgeOperation::PullRequestCheckoutInfo
                    | ForgeOperation::PullRequestTimeline
                    | ForgeOperation::PullRequestWorkflowRuns
                    | ForgeOperation::PullRequestDeployments
                    | ForgeOperation::PullRequestViewedFiles
                    | ForgeOperation::PullRequestCheckLog
                    | ForgeOperation::PullRequestDiff
                    | ForgeOperation::PullRequestDiffFileContents => Err(ForgeError::Transport),
                };
                if result.is_err() {
                    generation.retire(ForgeError::Transport);
                }
                result
            })
            .await
            .unwrap_or(Err(ForgeError::Timeout));
            result.map_err(|error| Box::new(error) as ForgeBackendError)
        }
        .boxed())
    }
}
