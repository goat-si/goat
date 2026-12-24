//! Host PR write admission, adapted from v1 `apps/server/src/pullRequest/PullRequestService.ts:1660-1770,2013-2080`.

use super::super::credentials::{CredentialIdentity, CredentialSnapshot};
use super::super::{
    AdmittedValue, Backend, DispatchFence, ExecutionContext, ForgeBackendError, ForgeError,
    ForgeOperation, ForgeRead, ForgeService, PullRequestRef, RepositoryRef, RequestKey,
    ScopedForgeBackend, State, invalidate_locked, map_backend_error, map_credential_error,
    request_matches_origin, valid_repository,
};
use super::{ForgeHost, ForgeHostError, LOCAL_EXECUTION_CONTEXT};
use goat2_contracts::{
    MergeCapabilities, PullRequestCapabilities, PullRequestPermissionsResult,
    PullRequestViewerPermissions,
};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, atomic::AtomicBool};

const WRITE_OUTCOME_UNKNOWN: &str =
    "The pull request write may have been applied; refresh before trying again.";
const HEAD_CHANGED: &str = "Pull request head changed.";
const OPERATION_NOT_PERMITTED: &str = "Pull request operation is not permitted.";
const ISSUE_OUTCOME_UNKNOWN: &str =
    "The issue write may have been applied; refresh before trying again.";

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IssuePermissions {
    account_id: String,
    create: bool,
    comment: bool,
    update: bool,
    close: bool,
    reopen: bool,
    metadata: bool,
}

/// Split the same host and credential scope into bounded batches.
fn watch_scope_batches<T: Eq + std::hash::Hash + Clone>(scopes: &[(String, T)]) -> Vec<Vec<usize>> {
    use std::collections::HashMap;
    let mut groups: HashMap<(String, T), Vec<usize>> = HashMap::new();
    for (index, (host, credential)) in scopes.iter().enumerate() {
        groups
            .entry((host.to_ascii_lowercase(), credential.clone()))
            .or_default()
            .push(index);
    }
    groups
        .into_values()
        .flat_map(|group| group.chunks(10).map(<[usize]>::to_vec).collect::<Vec<_>>())
        .collect()
}

struct WriteCredentialGuard {
    state: Arc<Mutex<State>>,
    identity: Option<CredentialIdentity>,
}
impl Drop for WriteCredentialGuard {
    fn drop(&mut self) {
        if let Some(identity) = &self.identity {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(entry) = state.admitted_values.get_mut(identity) {
                entry.waiters -= 1;
                if entry.waiters == 0 {
                    state.admitted_values.remove(identity);
                }
            }
        }
    }
}

impl ForgeService {
    async fn dispatch_fenced_json<F>(
        &self,
        snapshot: &CredentialSnapshot,
        call: F,
    ) -> Result<Value, ForgeError>
    where
        F: FnOnce(
            &dyn ScopedForgeBackend,
            DispatchFence,
        ) -> Result<
            futures_util::future::BoxFuture<'static, Result<Value, ForgeBackendError>>,
            ForgeBackendError,
        >,
    {
        let Backend::Scoped(backend) = &self.backend else {
            return Err(ForgeError::Unavailable);
        };
        let identity = snapshot.value().map(|value| {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let identity = snapshot.identity().clone();
            let entry = state
                .admitted_values
                .entry(identity.clone())
                .or_insert_with(|| AdmittedValue {
                    value: value.clone(),
                    waiters: 0,
                });
            entry.waiters += 1;
            identity
        });
        let _credential_guard = WriteCredentialGuard {
            state: self.state.clone(),
            identity,
        };
        let fence = DispatchFence {
            snapshot: snapshot.clone(),
            state: self.state.clone(),
            invalidated: Arc::new(AtomicBool::new(false)),
        };
        let future = snapshot
            .if_current(&self.state, || call(backend.as_ref(), fence))
            .map_err(map_credential_error)?
            .map_err(map_backend_error)?;
        let result = future.await.map_err(map_backend_error)?;
        if self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .admitted_values
            .values()
            .any(|entry| contains_secret(&result, entry.value.expose()))
        {
            return Err(ForgeError::Transport);
        }
        Ok(result)
    }

    async fn dispatch_pr_write(
        &self,
        request: &PullRequestRef,
        snapshot: &CredentialSnapshot,
        method: &str,
        input: &Value,
    ) -> Result<Value, ForgeError> {
        if !valid_repository(&request.repository)
            || !request_matches_origin(&request.host, snapshot.identity().origin())
        {
            return Err(ForgeError::Unavailable);
        }
        self.dispatch_fenced_json(snapshot, |backend, fence| {
            backend.dispatch_pr_write(
                request,
                method,
                input,
                snapshot.identity(),
                snapshot.value(),
                fence,
            )
        })
        .await
    }

    /// `quota.spend` under the admitted credential (RL-C1), fenced like a PR write so the
    /// helper only ever sees the snapshot that is current, and refused if the answer echoes it.
    pub(super) async fn dispatch_quota_spend(
        &self,
        snapshot: &CredentialSnapshot,
    ) -> Result<Value, ForgeError> {
        self.dispatch_fenced_json(snapshot, |backend, fence| {
            backend.dispatch_quota_spend(snapshot.identity(), snapshot.value(), fence)
        })
        .await
    }

    /// `repo.activity_feed` under the admitted credential, fenced and checked for echoed secrets.
    pub(super) async fn dispatch_repo_activity_feed(
        &self,
        request: &RepositoryRef,
        snapshot: &CredentialSnapshot,
        input: &Value,
    ) -> Result<Value, ForgeError> {
        if !valid_repository(&request.repository)
            || !request_matches_origin(&request.host, snapshot.identity().origin())
        {
            return Err(ForgeError::Unavailable);
        }
        self.dispatch_fenced_json(snapshot, |backend, fence| {
            backend.dispatch_repo_activity_feed(
                request,
                input,
                snapshot.identity(),
                snapshot.value(),
                fence,
            )
        })
        .await
    }
}

fn contains_secret(value: &Value, secret: &str) -> bool {
    match value {
        Value::String(s) => s.contains(secret),
        Value::Array(items) => items.iter().any(|item| contains_secret(item, secret)),
        Value::Object(items) => items
            .iter()
            .any(|(key, item)| key.contains(secret) || contains_secret(item, secret)),
        _ => false,
    }
}

struct InvalidateAfterDispatch<'a> {
    host: &'a ForgeHost,
    request: &'a PullRequestRef,
}
impl Drop for InvalidateAfterDispatch<'_> {
    fn drop(&mut self) {
        let mut requests = vec![self.request.clone()];
        if let Some(service) = &self.host.service {
            let same = |host: &str, repository: &str| {
                host.eq_ignore_ascii_case(&self.request.host)
                    && repository.eq_ignore_ascii_case(&self.request.repository)
            };
            {
                let mut state = service
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let references = state
                    .surfaces
                    .values()
                    .map(|surface| &surface.request)
                    .chain(state.cache.keys().map(|key| &key.request))
                    .chain(state.flights.keys().map(|key| &key.request))
                    .chain(state.generations.keys().map(|key| &key.request));
                for candidate in references {
                    if let RequestKey::Single(candidate) | RequestKey::PrRead(candidate, _) =
                        candidate
                        && candidate.number == self.request.number
                        && same(&candidate.host, &candidate.repository)
                        && !requests.contains(candidate)
                    {
                        requests.push(candidate.clone());
                    }
                }
                invalidate_locked(&mut state, |key| match &key.request {
                    RequestKey::Single(pr) | RequestKey::PrRead(pr, _) => {
                        pr.number == self.request.number && same(&pr.host, &pr.repository)
                    }
                    RequestKey::List(list) => same(&list.host, &list.repository),
                    RequestKey::Repository(_) => false,
                    // A cached search page may list this pull request under any repository.
                    RequestKey::Search(search) => {
                        search.host.eq_ignore_ascii_case(&self.request.host)
                    }
                });
            }
        }
        for request in requests {
            let _ = self.host.pr_invalidated.send(request);
        }
    }
}

impl ForgeHost {
    /// The wiring layer maps this distinct failure to a non-retryable unknown-outcome code.
    pub fn is_pull_request_write_outcome_unknown(error: &ForgeHostError) -> bool {
        matches!(error, ForgeHostError::Failed(message) if message == WRITE_OUTCOME_UNKNOWN)
            || matches!(error, ForgeHostError::Failed(message) if message == ISSUE_OUTCOME_UNKNOWN)
            || matches!(error, ForgeHostError::PartialRerunUnknown { .. })
    }

    /// Issue mutations use their own freshly read GitHub permissions and repository identity.
    pub async fn issue_write(
        &self,
        cwd: PathBuf,
        issue: goat2_contracts::PullRequestRef,
        method: &str,
        mut input: Value,
    ) -> Result<Value, ForgeHostError> {
        let expected_account = input
            .as_object_mut()
            .and_then(|map| map.remove("expectedAccountId"));
        if !issue_input_valid(method, &input) {
            return Err(ForgeHostError::InvalidRequest(
                "Invalid issue request.".into(),
            ));
        }
        let (service, request, source, snapshot) = self.pr_write_context(cwd, issue).await?;
        if snapshot.identity().provider() != "github"
            || !valid_repository(&request.repository)
            || !request_matches_origin(&request.host, snapshot.identity().origin())
        {
            return Err(ForgeHostError::Precondition(
                "Issue writes require the configured GitHub repository.".into(),
            ));
        }
        let origin = self
            .git
            .stdout(
                "issue.write_origin",
                &request.cwd,
                &["config", "--local", "--get", "remote.origin.url"],
            )
            .await
            .map_err(|_| ForgeHostError::Precondition("Issue repository is unavailable.".into()))?;
        let (host, repository) = super::parse_origin(&origin).ok_or_else(|| {
            ForgeHostError::Precondition("Issue repository is unavailable.".into())
        })?;
        if !host.eq_ignore_ascii_case(&request.host)
            || !repository.eq_ignore_ascii_case(&request.repository)
        {
            return Err(ForgeHostError::Precondition(
                "Issue repository does not match the checkout.".into(),
            ));
        }
        let raw = service
            .dispatch_pr_write(
                &request,
                &snapshot,
                "issue.capabilities",
                &serde_json::json!({}),
            )
            .await?;
        let capabilities: IssuePermissions = serde_json::from_value(raw.clone())
            .map_err(|_| ForgeHostError::Failed("Invalid issue permissions.".into()))?;
        if capabilities.account_id.is_empty()
            || capabilities.account_id.trim() != capabilities.account_id
            || capabilities.account_id.encode_utf16().count() > 512
            || capabilities.account_id.chars().any(char::is_control)
        {
            return Err(ForgeHostError::Failed("Invalid issue permissions.".into()));
        }
        if method == "issue.capabilities" {
            return Ok(raw);
        }
        if expected_account.as_ref().and_then(Value::as_str)
            != Some(capabilities.account_id.as_str())
        {
            return Err(ForgeHostError::Precondition(
                "The signed-in account changed.".into(),
            ));
        }
        let allowed = match method {
            "issue.candidates" => capabilities.metadata,
            "issue.create" => capabilities.create,
            "issue.comment" => capabilities.comment,
            "issue.update" => capabilities.update,
            "issue.state" if input.get("state").and_then(Value::as_str) == Some("closed") => {
                capabilities.close
            }
            "issue.state" => capabilities.reopen,
            _ => false,
        };
        if !allowed
            || ((input.get("labels").is_some() || input.get("assignees").is_some())
                && !capabilities.metadata)
        {
            return Err(ForgeHostError::Precondition(
                "Issue operation is not permitted.".into(),
            ));
        }
        for (field, candidate_field) in [("labels", "labels"), ("assignees", "assignees")] {
            if let Some(items) = input.get(field).and_then(Value::as_array) {
                for name in items.iter().filter_map(Value::as_str) {
                    let candidates = service
                        .dispatch_pr_write(
                            &request,
                            &snapshot,
                            "issue.candidates",
                            &serde_json::json!({"query": name}),
                        )
                        .await
                        .map_err(|_| {
                            ForgeHostError::Precondition("Issue candidates are unavailable.".into())
                        })?;
                    if !candidates
                        .get(candidate_field)
                        .and_then(Value::as_array)
                        .is_some_and(|values| {
                            values.iter().any(|candidate| {
                                candidate
                                    .as_str()
                                    .is_some_and(|candidate| candidate.eq_ignore_ascii_case(name))
                            })
                        })
                    {
                        return Err(ForgeHostError::Precondition(
                            "Issue metadata is not an available candidate.".into(),
                        ));
                    }
                }
            }
        }
        let fresh = source
            .snapshot()
            .await
            .map_err(|_| ForgeHostError::Unavailable("forge credential unavailable".into()))?;
        if fresh.identity() != snapshot.identity() {
            return Err(ForgeHostError::Precondition(
                "Forge credential changed.".into(),
            ));
        }
        let mutation = method != "issue.candidates";
        let _invalidate = mutation.then(|| InvalidateAfterDispatch {
            host: self,
            request: &request,
        });
        let result = service
            .dispatch_pr_write(&request, &snapshot, method, &input)
            .await
            .map_err(|error| {
                if matches!(error, ForgeError::WritePrecondition) {
                    ForgeHostError::Precondition("Issue operation is not permitted.".into())
                } else if mutation {
                    ForgeHostError::Failed(ISSUE_OUTCOME_UNKNOWN.into())
                } else {
                    error.into()
                }
            })?;
        let valid = match method {
            "issue.create" => {
                let number = result
                    .get("number")
                    .and_then(Value::as_u64)
                    .filter(|number| *number > 0 && *number <= i32::MAX as u64);
                let url = result
                    .get("url")
                    .and_then(Value::as_str)
                    .and_then(|value| url::Url::parse(value).ok());
                let origin = url::Url::parse(&format!("https://{}", request.host)).ok();
                result.as_object().is_some_and(|object| object.len() == 2)
                    && number
                        .zip(url)
                        .zip(origin)
                        .is_some_and(|((number, url), origin)| {
                            url.scheme() == "https"
                                && url.username().is_empty()
                                && url.password().is_none()
                                && url.query().is_none()
                                && url.fragment().is_none()
                                && url.origin() == origin.origin()
                                && url.path().eq_ignore_ascii_case(&format!(
                                    "/{}/issues/{number}",
                                    request.repository
                                ))
                        })
            }
            "issue.candidates" => {
                result.as_object().is_some_and(|object| object.len() == 3)
                    && ["labels", "assignees"].iter().all(|key| {
                        result
                            .get(*key)
                            .and_then(Value::as_array)
                            .is_some_and(|items| {
                                items.len() <= 30
                                    && items.iter().all(|v| {
                                        v.as_str().is_some_and(|s| {
                                            !s.is_empty() && s.encode_utf16().count() <= 256
                                        })
                                    })
                            })
                    })
                    && result.get("truncated").and_then(Value::as_bool).is_some()
            }
            _ => result.as_object().is_some_and(|object| object.is_empty()),
        };
        if !valid {
            return Err(ForgeHostError::Failed(
                if mutation {
                    ISSUE_OUTCOME_UNKNOWN
                } else {
                    "Invalid issue candidates."
                }
                .into(),
            ));
        }
        Ok(result)
    }

    /// The pull request's head moved away from the head the write was bound to; nothing was written.
    pub fn is_pull_request_head_changed(error: &ForgeHostError) -> bool {
        matches!(error, ForgeHostError::Precondition(message) if message == HEAD_CHANGED)
    }

    /// The provider or the signed-in account may not do this write; nothing was written.
    pub fn is_pull_request_write_not_permitted(error: &ForgeHostError) -> bool {
        matches!(error, ForgeHostError::Precondition(message) if message == OPERATION_NOT_PERMITTED)
    }

    pub async fn pull_request_capabilities(
        &self,
        cwd: PathBuf,
        pr: goat2_contracts::PullRequestRef,
    ) -> Result<PullRequestPermissionsResult, ForgeHostError> {
        self.pull_request_capabilities_for_account(cwd, pr, None)
            .await
    }

    pub async fn pull_request_capabilities_for_account(
        &self,
        cwd: PathBuf,
        pr: goat2_contracts::PullRequestRef,
        expected_account: Option<&str>,
    ) -> Result<PullRequestPermissionsResult, ForgeHostError> {
        let (service, request, source, snapshot) = self.pr_write_context(cwd, pr).await?;
        if let Some(expected) = expected_account {
            if expected.is_empty()
                || expected.trim() != expected
                || expected.encode_utf16().count() > 512
            {
                return Err(ForgeHostError::InvalidRequest(
                    "Invalid expected account identity.".into(),
                ));
            }
            verify_expected_account(service, &request, &snapshot, expected).await?;
        }
        let result = service
            .dispatch_pr_write(
                &request,
                &snapshot,
                "pr.capabilities",
                &serde_json::json!({}),
            )
            .await?;
        let fresh = source
            .snapshot()
            .await
            .map_err(|_| ForgeHostError::Unavailable("forge credential unavailable".into()))?;
        if fresh.identity() != snapshot.identity() {
            return Err(ForgeHostError::Precondition(
                "Forge credential changed.".into(),
            ));
        }
        let permissions: PullRequestPermissionsResult = serde_json::from_value(result)
            .map_err(|_| ForgeHostError::Failed("Invalid forge capability response.".into()))?;
        if let Some(expected) = expected_account
            && permissions.account_id.as_deref() != Some(expected)
        {
            return Err(ForgeHostError::Precondition(
                "The signed-in account could not be verified.".into(),
            ));
        }
        Ok(permissions)
    }

    async fn pr_write_context(
        &self,
        cwd: PathBuf,
        pr: goat2_contracts::PullRequestRef,
    ) -> Result<
        (
            &ForgeService,
            PullRequestRef,
            Arc<dyn super::super::credentials::CredentialSource>,
            CredentialSnapshot,
        ),
        ForgeHostError,
    > {
        self.pr_write_context_in(cwd, pr, None).await
    }

    async fn pr_write_context_in(
        &self,
        cwd: PathBuf,
        pr: goat2_contracts::PullRequestRef,
        sweep: Option<&super::ForgeCredentialSweep>,
    ) -> Result<
        (
            &ForgeService,
            PullRequestRef,
            Arc<dyn super::super::credentials::CredentialSource>,
            CredentialSnapshot,
        ),
        ForgeHostError,
    > {
        if !cwd.is_absolute() {
            return Err(ForgeHostError::InvalidRequest(
                "cwd must be an absolute path.".into(),
            ));
        }
        let service = self.service.as_ref().ok_or_else(|| {
            ForgeHostError::Unavailable("forge service is not configured on this host".into())
        })?;
        let request = PullRequestRef {
            cwd,
            host: pr.host,
            repository: pr.repository,
            number: pr.number,
        };
        let (source, snapshot) = match sweep {
            Some(sweep) => {
                self.resolve_credential_snapshot(&request.host, &request.repository, Some(sweep))
                    .await?
            }
            None => {
                let (source, _) = self
                    .resolve_credential_source(
                        Some(&request.host),
                        Some(request.repository.as_str()),
                    )
                    .await?;
                let snapshot = source.snapshot().await.map_err(|_| {
                    ForgeHostError::Unavailable("forge credential unavailable".into())
                })?;
                (source, snapshot)
            }
        };
        Ok((service, request, source, snapshot))
    }

    async fn pr_write(
        &self,
        cwd: PathBuf,
        pr: goat2_contracts::PullRequestRef,
        method: &str,
        mut input: Value,
    ) -> Result<Value, ForgeHostError> {
        let expected_account = match input
            .as_object_mut()
            .and_then(|object| object.remove("expectedAccountId"))
        {
            None => None,
            Some(Value::String(value))
                if !value.is_empty()
                    && value.trim() == value
                    && value.encode_utf16().count() <= 512 =>
            {
                Some(value)
            }
            Some(_) => {
                return Err(ForgeHostError::InvalidRequest(
                    "Invalid expected account identity.".into(),
                ));
            }
        };
        validate_input(method, &input)?;
        let (service, request, source, snapshot) = self.pr_write_context(cwd, pr).await?;
        // v1 PullRequestService.ts:2019 refuses revision-specific reviews outside GitHub.
        if method == "pr.submit_review"
            && input.get("revision").is_some()
            && snapshot.identity().provider() != "github"
        {
            return Err(ForgeHostError::Precondition(
                "This host cannot submit a review at the selected revision.".into(),
            ));
        }
        if (input.get("baseRefName").is_some() || method == "pr.base_candidates")
            && snapshot.identity().provider() != "github"
        {
            return Err(ForgeHostError::Precondition(
                "Changing the base is unavailable on this provider.".into(),
            ));
        }
        if let Some(expected) = expected_account {
            verify_expected_account(service, &request, &snapshot, &expected).await?;
        }
        let raw = service
            .dispatch_pr_write(
                &request,
                &snapshot,
                "pr.capabilities",
                &serde_json::json!({}),
            )
            .await?;
        let permissions: PullRequestPermissionsResult = serde_json::from_value(raw)
            .map_err(|_| ForgeHostError::Failed("Invalid forge capability response.".into()))?;
        let detail = if method == "pr.run_action"
            || method == "pr.submit_review"
            || input.get("baseRefName").is_some()
        {
            match service
                .read_fresh_scoped(
                    request.clone(),
                    ExecutionContext {
                        execution: LOCAL_EXECUTION_CONTEXT.into(),
                        operation: ForgeOperation::PullRequestDetail,
                    },
                    source.clone(),
                )
                .await?
            {
                ForgeRead::Detail(detail) => Some(detail),
                ForgeRead::DetailWithAssignees(detail) => Some(detail.detail),
                _ => {
                    return Err(ForgeHostError::Failed(
                        "Invalid forge detail response.".into(),
                    ));
                }
            }
        } else {
            None
        };
        if input.get("baseRefName").is_some()
            && !detail
                .as_ref()
                .is_some_and(|d| d.summary.state == goat2_contracts::PullRequestState::Open)
        {
            return Err(ForgeHostError::Precondition(
                "Pull request is not open.".into(),
            ));
        }
        let merge = detail
            .as_ref()
            .and_then(|d| d.merge_capabilities.clone())
            .map(Into::into);
        select_default_method(
            method,
            &mut input,
            &permissions.capabilities,
            &permissions.viewer_permissions,
            merge.as_ref(),
        )?;
        authorize(
            method,
            &input,
            &permissions.capabilities,
            &permissions.viewer_permissions,
            merge.as_ref(),
        )?;
        if let Some(base) = input.get("baseRefName").and_then(Value::as_str) {
            let candidates = service
                .dispatch_pr_write(
                    &request,
                    &snapshot,
                    "pr.base_candidates",
                    &serde_json::json!({}),
                )
                .await
                .map_err(|_| {
                    ForgeHostError::Precondition("Base branches are unavailable.".into())
                })?;
            if !valid_response("pr.base_candidates", &candidates, &request)
                || !candidates
                    .get("candidates")
                    .and_then(Value::as_array)
                    .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(base)))
            {
                return Err(ForgeHostError::Precondition(
                    "Base branch is not an available candidate.".into(),
                ));
            }
        }
        if method == "pr.run_action"
            && matches!(
                input.get("action").and_then(Value::as_str),
                Some("merge" | "enable-auto-merge" | "enqueue-merge-queue")
            )
        {
            let hold = service
                .dispatch_pr_write(&request, &snapshot, "pr.merge_hold", &serde_json::json!({}))
                .await?;
            let object = hold
                .as_object()
                .filter(|o| o.len() == 1 && o.contains_key("reason"))
                .ok_or_else(|| ForgeHostError::Failed("Invalid merge hold response.".into()))?;
            match object.get("reason") {
                Some(Value::Null) => {}
                Some(Value::String(reason))
                    if ["draft", "label", "description"].contains(&reason.as_str()) =>
                {
                    return Err(ForgeHostError::Precondition(
                        "Pull request is on hold; clear the hold before merging.".into(),
                    ));
                }
                _ => {
                    return Err(ForgeHostError::Failed(
                        "Invalid merge hold response.".into(),
                    ));
                }
            }
        }
        if let Some(expected) = input
            .get(if method == "pr.run_action" {
                "headSha"
            } else {
                "expectedHeadSha"
            })
            .and_then(Value::as_str)
        {
            let actual = detail
                .as_ref()
                .and_then(|d| d.head_sha.as_deref())
                .ok_or_else(|| {
                    ForgeHostError::Precondition("Pull request head is unavailable.".into())
                })?;
            let matches = if expected.len() >= 7 && expected.bytes().all(|b| b.is_ascii_hexdigit())
            {
                actual
                    .to_ascii_lowercase()
                    .starts_with(&expected.to_ascii_lowercase())
            } else {
                actual == expected
            };
            if !matches {
                return Err(ForgeHostError::Precondition(HEAD_CHANGED.into()));
            }
            if method == "pr.submit_review" {
                input["expectedHeadSha"] = Value::String(actual.to_owned());
            }
        }
        let fresh = source
            .snapshot()
            .await
            .map_err(|_| ForgeHostError::Unavailable("forge credential unavailable".into()))?;
        if fresh.identity() != snapshot.identity() {
            return Err(ForgeHostError::Precondition(
                "Forge credential changed.".into(),
            ));
        }
        if method == "pr.run_action"
            && input.get("action").and_then(Value::as_str) == Some("dequeue-merge-queue")
        {
            let admitted_head = detail
                .as_ref()
                .and_then(|d| d.head_sha.as_deref())
                .ok_or_else(|| {
                    ForgeHostError::Precondition("Pull request head is unavailable.".into())
                })?;
            let latest = service
                .read_fresh_scoped(
                    request.clone(),
                    ExecutionContext {
                        execution: LOCAL_EXECUTION_CONTEXT.into(),
                        operation: ForgeOperation::PullRequestDetail,
                    },
                    source.clone(),
                )
                .await?;
            let ForgeRead::Detail(latest) = latest else {
                return Err(ForgeHostError::Failed(
                    "Invalid forge detail response.".into(),
                ));
            };
            if latest.head_sha.as_deref() != Some(admitted_head) {
                return Err(ForgeHostError::Precondition(HEAD_CHANGED.into()));
            }
        }
        let mutation = !matches!(
            method,
            "pr.reviewer_candidates"
                | "pr.label_candidates"
                | "pr.base_candidates"
                | "pr.assignee_candidates"
                | "pr.milestone_candidates"
        );
        let _invalidate = mutation.then(|| InvalidateAfterDispatch {
            host: self,
            request: &request,
        });
        let result = service
            .dispatch_pr_write(&request, &snapshot, method, &input)
            .await
            .map_err(|error| {
                if mutation {
                    if matches!(error, ForgeError::WritePrecondition) {
                        ForgeHostError::Precondition(
                            "Pull request item does not belong to this request.".into(),
                        )
                    } else if let ForgeError::PartialRerunUnknown { accepted_runs } = error
                        && method == "pr.run_action"
                        && input.get("action").and_then(Value::as_str) == Some("rerun-all-checks")
                    {
                        ForgeHostError::PartialRerunUnknown { accepted_runs }
                    } else {
                        ForgeHostError::Failed(WRITE_OUTCOME_UNKNOWN.into())
                    }
                } else {
                    error.into()
                }
            })?;
        if !valid_response(method, &result, &request) {
            return Err(ForgeHostError::Failed(
                if mutation {
                    WRITE_OUTCOME_UNKNOWN
                } else {
                    "Invalid forge response."
                }
                .into(),
            ));
        }
        Ok(result)
    }
}

async fn verify_expected_account(
    service: &ForgeService,
    request: &PullRequestRef,
    snapshot: &CredentialSnapshot,
    expected: &str,
) -> Result<(), ForgeHostError> {
    let denied =
        || ForgeHostError::Precondition("The signed-in account could not be verified.".into());
    let result = service
        .dispatch_pr_write(
            request,
            snapshot,
            "pr.routing_identity",
            &serde_json::json!({}),
        )
        .await
        .map_err(|_| denied())?;
    let object = result
        .as_object()
        .filter(|o| {
            o.len() == 2
                && o.get("viewer")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty())
        })
        .ok_or_else(denied)?;
    if object.get("accountId").and_then(Value::as_str) != Some(expected) {
        return Err(denied());
    }
    Ok(())
}

macro_rules! host_methods {
    ($($name:ident => $method:literal),* $(,)?) => { impl ForgeHost { $(
        pub async fn $name(&self, cwd: PathBuf, pr: goat2_contracts::PullRequestRef, input: Value) -> Result<Value, ForgeHostError> {
            self.pr_write(cwd, pr, $method, input).await
        }
    )* } };
}
host_methods! {
    pull_request_run_action => "pr.run_action", pull_request_update => "pr.update",
    pull_request_comment => "pr.comment", pull_request_update_comment => "pr.update_comment",
    pull_request_submit_review => "pr.submit_review", pull_request_reply_thread => "pr.reply_thread",
    pull_request_set_thread_resolution => "pr.set_thread_resolution", pull_request_set_reaction => "pr.set_reaction", pull_request_set_file_viewed => "pr.set_file_viewed",
    pull_request_reviewer_candidates => "pr.reviewer_candidates", pull_request_request_reviewers => "pr.request_reviewers",
    pull_request_base_candidates => "pr.base_candidates",
    pull_request_label_candidates => "pr.label_candidates", pull_request_set_labels => "pr.set_labels",
    pull_request_assignee_candidates => "pr.assignee_candidates", pull_request_set_assignees => "pr.set_assignees",
    pull_request_milestone_candidates => "pr.milestone_candidates", pull_request_set_milestone => "pr.set_milestone",
}

#[path = "pr_writes_authorization.rs"]
mod authorization;
#[path = "pr_writes_validation.rs"]
mod validation;
use authorization::{authorize, select_default_method};
use validation::{issue_input_valid, valid_response, validate_input};

#[path = "watch_fingerprints.rs"]
mod watch_fingerprints;
pub(crate) use watch_fingerprints::{
    FingerprintCache, FingerprintUse, ResolvedCredential, ScopedPr, Selection,
};

#[cfg(test)]
#[path = "pr_writes_tests.rs"]
mod tests;

#[path = "pr_writes_stack.rs"]
mod stack;
