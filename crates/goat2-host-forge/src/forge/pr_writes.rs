//! Host PR write admission, adapted from v1 `apps/server/src/pullRequest/PullRequestService.ts:1660-1770,2013-2080`.

use super::super::credentials::{CredentialIdentity, CredentialSnapshot};
use super::super::{
    AdmittedValue, Backend, DispatchFence, ExecutionContext, ForgeError, ForgeOperation, ForgeRead,
    ForgeService, PullRequestRef, RequestKey, State, invalidate_locked, map_backend_error,
    map_credential_error, request_matches_origin, valid_repository,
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

fn issue_input_valid(method: &str, input: &Value) -> bool {
    let Some(map) = input.as_object() else {
        return false;
    };
    let text = |name: &str, limit: usize, required: bool| match map.get(name) {
        None => !required,
        Some(Value::String(value)) => {
            value.encode_utf16().count() <= limit && (!required || !value.trim().is_empty())
        }
        _ => false,
    };
    let names = |name: &str, limit: usize| match map.get(name) {
        None => true,
        Some(Value::Array(items)) if items.len() <= 30 => {
            let mut seen = std::collections::HashSet::new();
            items.iter().all(|item| {
                item.as_str().is_some_and(|value| {
                    !value.is_empty()
                        && value.trim() == value
                        && value.encode_utf16().count() <= limit
                        && !value.chars().any(char::is_control)
                        && seen.insert(value.to_lowercase())
                })
            })
        }
        _ => false,
    };
    let keys = |allowed: &[&str]| map.keys().all(|key| allowed.contains(&key.as_str()));
    match method {
        "issue.capabilities" => map.is_empty(),
        "issue.candidates" => {
            keys(&["query"])
                && text("query", 100, false)
                && map.get("query").is_none_or(|value| {
                    value
                        .as_str()
                        .is_some_and(|q| !q.is_empty() && q.trim() == q)
                })
        }
        "issue.create" => {
            keys(&["title", "body", "labels", "assignees"])
                && text("title", 1024, true)
                && map.contains_key("body")
                && text("body", 65536, false)
                && names("labels", 256)
                && names("assignees", 100)
        }
        "issue.comment" => keys(&["body"]) && text("body", 65536, true),
        "issue.update" => {
            keys(&["title", "body", "labels", "assignees"])
                && !map.is_empty()
                && text("title", 1024, false)
                && map
                    .get("title")
                    .is_none_or(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()))
                && text("body", 65536, false)
                && names("labels", 256)
                && names("assignees", 100)
        }
        "issue.state" => {
            keys(&["state", "stateReason"])
                && match (
                    map.get("state").and_then(Value::as_str),
                    map.get("stateReason"),
                ) {
                    (Some("open"), None | Some(Value::String(_))) => map
                        .get("stateReason")
                        .is_none_or(|v| v.as_str() == Some("reopened")),
                    (Some("closed"), None) => true,
                    (Some("closed"), Some(Value::String(reason))) => {
                        matches!(reason.as_str(), "completed" | "not_planned")
                    }
                    _ => false,
                }
        }
        _ => false,
    }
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
            let mut state = self.state.lock().expect("forge state poisoned");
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
        let Backend::Scoped(backend) = &self.backend else {
            return Err(ForgeError::Unavailable);
        };
        let identity = snapshot.value().map(|value| {
            let mut state = self.state.lock().expect("forge state poisoned");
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
            .if_current(&self.state, || {
                backend.dispatch_pr_write(
                    request,
                    method,
                    input,
                    snapshot.identity(),
                    snapshot.value(),
                    fence,
                )
            })
            .map_err(map_credential_error)?
            .map_err(map_backend_error)?;
        let result = future.await.map_err(map_backend_error)?;
        if self
            .state
            .lock()
            .expect("forge state poisoned")
            .admitted_values
            .values()
            .any(|entry| contains_secret(&result, entry.value.expose()))
        {
            return Err(ForgeError::Transport);
        }
        Ok(result)
    }

    /// `quota.spend` under the admitted credential (RL-C1), fenced like a PR write so the
    /// helper only ever sees the snapshot that is current, and refused if the answer echoes it.
    pub(super) async fn dispatch_quota_spend(
        &self,
        snapshot: &CredentialSnapshot,
    ) -> Result<Value, ForgeError> {
        let Backend::Scoped(backend) = &self.backend else {
            return Err(ForgeError::Unavailable);
        };
        let identity = snapshot.value().map(|value| {
            let mut state = self.state.lock().expect("forge state poisoned");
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
            .if_current(&self.state, || {
                backend.dispatch_quota_spend(snapshot.identity(), snapshot.value(), fence)
            })
            .map_err(map_credential_error)?
            .map_err(map_backend_error)?;
        let result = future.await.map_err(map_backend_error)?;
        if self
            .state
            .lock()
            .expect("forge state poisoned")
            .admitted_values
            .values()
            .any(|entry| contains_secret(&result, entry.value.expose()))
        {
            return Err(ForgeError::Transport);
        }
        Ok(result)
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
                let mut state = service.state.lock().expect("forge state poisoned");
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

    /// Read bounded GitHub watch fingerprints under separately verified credential snapshots.
    /// Other forges answer `NotOffered`; missing aliases, stale credentials and batch errors answer
    /// `Missing` per PR. A rate limit or quota refusal fails the whole call, so the caller stops
    /// its sweep.
    pub async fn pull_request_watch_fingerprints(
        &self,
        targets: &[(PathBuf, goat2_contracts::PullRequestRef)],
    ) -> Result<Vec<super::super::protocol::WatchFingerprintRead>, ForgeHostError> {
        use super::super::protocol::{PullRequestWatchFingerprint, WatchFingerprintRead};
        use sha2::{Digest, Sha256};
        type Prepared = (
            usize,
            PullRequestRef,
            Arc<dyn super::super::credentials::CredentialSource>,
            CredentialSnapshot,
        );
        let mut output = vec![WatchFingerprintRead::NotOffered; targets.len()];
        let mut prepared: Vec<Prepared> = Vec::new();
        for (index, (cwd, pr)) in targets.iter().enumerate() {
            let Ok((_, request, source, snapshot)) =
                self.pr_write_context(cwd.clone(), pr.clone()).await
            else {
                continue;
            };
            if snapshot.identity().provider() != "github"
                || request.number.get() > i32::MAX as u32
                || !valid_repository(&request.repository)
                || !request_matches_origin(&request.host, snapshot.identity().origin())
            {
                continue;
            }
            output[index] = WatchFingerprintRead::Missing;
            prepared.push((index, request, source, snapshot));
        }
        let scopes: Vec<_> = prepared
            .iter()
            .map(|entry| (entry.1.host.clone(), entry.3.identity().clone()))
            .collect();
        for group in watch_scope_batches(&scopes) {
            let chunk: Vec<_> = group.iter().map(|index| &prepared[*index]).collect();
            let identity = chunk[0].3.identity().clone();
            let mut current = Vec::new();
            for entry in chunk {
                if entry
                    .2
                    .snapshot()
                    .await
                    .is_ok_and(|fresh| fresh.identity() == entry.3.identity())
                {
                    current.push(entry);
                }
            }
            let Some(first) = current.first() else {
                continue;
            };
            let Some(service) = self.service.as_ref() else {
                continue;
            };
            let items: Vec<_> = current.iter().map(|entry| serde_json::json!({"repository": entry.1.repository, "number": entry.1.number.get()})).collect();
            let value = match service
                .dispatch_pr_write(
                    &first.1,
                    &first.3,
                    "pr.watch_fingerprints",
                    &serde_json::json!({"items": items}),
                )
                .await
            {
                Ok(value) => value,
                Err(ForgeError::RateLimited { retry_at }) => {
                    return Err(ForgeHostError::RateLimited { retry_at });
                }
                Err(_) => continue,
            };
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Reply {
                fingerprints: Vec<Option<PullRequestWatchFingerprint>>,
            }
            let Ok(reply) = serde_json::from_value::<Reply>(value) else {
                continue;
            };
            if reply.fingerprints.len() != current.len() {
                continue;
            }
            let scope = identity.watch_scope_key();
            let digest = |value: &str| -> Option<String> {
                (value.len() == 64
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
                .then(|| {
                    format!(
                        "{:x}",
                        Sha256::digest(format!("{scope}:{value}").as_bytes())
                    )
                })
            };
            for (entry, fingerprint) in current.into_iter().zip(reply.fingerprints) {
                let Some((status, remarks, updated)) = fingerprint.and_then(|value| {
                    Some((
                        digest(&value.status)?,
                        digest(&value.remarks)?,
                        digest(&value.updated)?,
                    ))
                }) else {
                    continue;
                };
                if !entry
                    .2
                    .snapshot()
                    .await
                    .is_ok_and(|fresh| fresh.identity() == entry.3.identity())
                {
                    continue;
                }
                output[entry.0] = WatchFingerprintRead::Found(PullRequestWatchFingerprint {
                    status,
                    remarks,
                    updated,
                });
            }
        }
        Ok(output)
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
        let (source, _) = self
            .resolve_credential_source(Some(&request.host), Some(request.repository.as_str()))
            .await?;
        let snapshot = source
            .snapshot()
            .await
            .map_err(|_| ForgeHostError::Unavailable("forge credential unavailable".into()))?;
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

fn select_default_method(
    method: &str,
    input: &mut Value,
    caps: &PullRequestCapabilities,
    viewer: &PullRequestViewerPermissions,
    merge: Option<&MergeCapabilities>,
) -> Result<(), ForgeHostError> {
    if method != "pr.run_action" {
        return Ok(());
    }
    let action = input
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    if matches!(action.as_str(), "merge" | "enable-auto-merge")
        && input.get("mergeMethod").is_none()
    {
        let selected = ["merge", "squash", "rebase", "fast-forward"]
            .into_iter()
            .find(|strategy| {
                caps.merge_methods.iter().any(|value| value == strategy)
                    && (input.get("headSha").is_none()
                        || caps
                            .expected_head_merge_methods
                            .as_ref()
                            .is_some_and(|v| v.iter().any(|value| value == strategy)))
                    && merge.is_some_and(|m| match *strategy {
                        "merge" => m.merge,
                        "squash" => m.squash,
                        "rebase" => m.rebase,
                        _ => m.fast_forward == Some(true),
                    })
            })
            .ok_or_else(|| ForgeHostError::Precondition("No merge method is available.".into()))?;
        input["mergeMethod"] = Value::String(selected.into());
    }
    if action == "update-branch" && input.get("updateMethod").is_none() {
        let selected = ["merge", "rebase"]
            .into_iter()
            .find(|strategy| {
                caps.update_methods
                    .as_ref()
                    .is_some_and(|v| v.iter().any(|x| x == strategy))
                    && viewer
                        .update_methods
                        .as_ref()
                        .is_some_and(|v| v.iter().any(|x| x == strategy))
            })
            .ok_or_else(|| {
                ForgeHostError::Precondition("No branch update method is available.".into())
            })?;
        input["updateMethod"] = Value::String(selected.into());
    }
    Ok(())
}

fn valid_response(method: &str, value: &Value, request: &PullRequestRef) -> bool {
    let Some(object) = value.as_object() else {
        return false;
    };
    match method {
        "pr.run_action" => {
            object.keys().all(|key| key == "summary")
                && object.get("summary").is_none_or(|summary| {
                    serde_json::from_value::<goat2_contracts::PullRequestSummary>(summary.clone())
                        .is_ok_and(|s| {
                            s.host == request.host
                                && s.repository == request.repository
                                && s.number == request.number
                        })
                })
        }
        "pr.reviewer_candidates" => serde_json::from_value::<
            goat2_contracts::PullRequestReviewerCandidateList,
        >(value.clone())
        .is_ok(),
        "pr.base_candidates" => {
            object.len() == 2
                && value.get("truncated").is_some_and(Value::is_boolean)
                && value
                    .get("candidates")
                    .and_then(Value::as_array)
                    .is_some_and(|items| {
                        items.len() <= 100
                            && items.iter().all(|v| {
                                v.as_str().is_some_and(|s| {
                                    !s.is_empty()
                                        && s.trim() == s
                                        && s.len() <= 255
                                        && !s.chars().any(|c| c.is_control() || c == ' ')
                                })
                            })
                    })
        }
        "pr.label_candidates" => {
            serde_json::from_value::<goat2_contracts::PullRequestLabelCandidateList>(value.clone())
                .is_ok()
        }
        "pr.assignee_candidates" => serde_json::from_value::<
            goat2_contracts::PullRequestAssigneeCandidateList,
        >(value.clone())
        .is_ok(),
        "pr.milestone_candidates" => serde_json::from_value::<
            goat2_contracts::PullRequestMilestoneCandidateList,
        >(value.clone())
        .is_ok(),
        _ => object.is_empty(),
    }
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

fn validate_input(method: &str, input: &Value) -> Result<(), ForgeHostError> {
    let fields: &[&str] = match method {
        "pr.run_action" => &[
            "action",
            "headSha",
            "mergeMethod",
            "updateMethod",
            "stackNumber",
            "expectedStackHeads",
            "replyWithSummary",
            "runId",
            "reviewId",
            "message",
            "workflowId",
            "workflowInputs",
            "environmentIds",
        ],
        "pr.update" => &["title", "body", "maintainerCanModify", "baseRefName"],
        "pr.comment" => &["body"],
        "pr.update_comment" => &["commentId", "kind", "body"],
        "pr.submit_review" => &["expectedHeadSha", "verdict", "body", "comments", "revision"],
        "pr.reply_thread" => &["threadId", "body"],
        "pr.set_thread_resolution" => &["threadId", "resolved"],
        "pr.set_reaction" => &["subjectId", "content", "reacted"],
        "pr.set_file_viewed" => &["path", "viewed"],
        "pr.reviewer_candidates" => &["query"],
        "pr.request_reviewers" => &["reviewers", "requested"],
        "pr.label_candidates" => &[],
        "pr.base_candidates" => &[],
        "pr.set_labels" => &["labels", "applied"],
        "pr.assignee_candidates" => &["query"],
        "pr.set_assignees" => &["assignees", "assigned"],
        "pr.milestone_candidates" => &["query"],
        "pr.set_milestone" => &["milestone"],
        _ => {
            return Err(ForgeHostError::InvalidRequest(
                "Unknown pull request operation.".into(),
            ));
        }
    };
    let object = input
        .as_object()
        .ok_or_else(|| ForgeHostError::InvalidRequest("Invalid pull request input.".into()))?;
    if object.keys().any(|key| !fields.contains(&key.as_str())) {
        return Err(ForgeHostError::InvalidRequest(
            "Invalid pull request input.".into(),
        ));
    }
    let invalid = || ForgeHostError::InvalidRequest("Invalid pull request input.".into());
    let mut complete = object.clone();
    complete.insert("projectId".into(), Value::String("host".into()));
    complete.insert("repository".into(), Value::String("fixture/repo".into()));
    complete.insert("number".into(), Value::from(1));
    let value = Value::Object(complete);
    macro_rules! parse {
        ($ty:ty) => {
            serde_json::from_value::<$ty>(value).map_err(|_| invalid())?
        };
    }
    let nonempty = |s: &str| !s.is_empty() && s.trim() == s;
    let body = |s: &str| !s.trim().is_empty() && s.encode_utf16().count() <= 65_536;
    let ok = match method {
        "pr.run_action" => {
            let v = parse!(goat2_contracts::PullRequestActionInput);
            if v.action == goat2_contracts::PullRequestAction::DispatchWorkflow {
                let valid_inputs = v.workflow_inputs.as_ref().is_some_and(|inputs| {
                    inputs.len() <= 10
                        && inputs.iter().all(|(key, value)| {
                            !key.is_empty()
                                && key.len() <= 100
                                && key.bytes().enumerate().all(|(index, ch)| {
                                    ch.is_ascii_alphabetic()
                                        || ch == b'_'
                                        || (index > 0 && (ch.is_ascii_digit() || ch == b'-'))
                                })
                                && value.encode_utf16().count() <= 1024
                                && !value.chars().any(char::is_control)
                        })
                });
                return if v.head_sha.as_deref().is_some_and(nonempty)
                    && v.workflow_id
                        .is_some_and(|id| id > 0 && id <= 9_007_199_254_740_991)
                    && valid_inputs
                    && object.keys().all(|key| {
                        ["action", "headSha", "workflowId", "workflowInputs"]
                            .contains(&key.as_str())
                    }) {
                    Ok(())
                } else {
                    Err(invalid())
                };
            }
            if v.workflow_id.is_some() || v.workflow_inputs.is_some() {
                return Err(invalid());
            }
            v.head_sha.as_deref().is_none_or(nonempty)
                && v.expected_stack_heads
                    .as_ref()
                    .is_none_or(|items| items.iter().all(|x| nonempty(&x.head_sha)))
                && if matches!(
                    v.action,
                    goat2_contracts::PullRequestAction::ApproveDeployment
                        | goat2_contracts::PullRequestAction::RejectDeployment
                ) {
                    v.review_id.is_none()
                        && v.head_sha.as_deref().is_some_and(nonempty)
                        && v.run_id
                            .is_some_and(|id| id > 0 && id <= 9_007_199_254_740_991)
                        && v.message
                            .as_deref()
                            .is_none_or(|s| s.encode_utf16().count() <= 1024)
                        && v.environment_ids.as_ref().is_some_and(|ids| {
                            !ids.is_empty()
                                && ids.len() <= 30
                                && ids.iter().all(|id| *id > 0 && *id <= 9_007_199_254_740_991)
                                && ids.iter().collect::<std::collections::HashSet<_>>().len()
                                    == ids.len()
                        })
                        && object.keys().all(|key| {
                            ["action", "headSha", "runId", "environmentIds", "message"]
                                .contains(&key.as_str())
                        })
                } else if v.action == goat2_contracts::PullRequestAction::DismissReview {
                    v.review_id.as_deref().is_some_and(nonempty)
                        && v.message.as_deref().is_some_and(|s| {
                            !s.trim().is_empty() && s.encode_utf16().count() <= 1024
                        })
                        && object
                            .keys()
                            .all(|key| ["action", "reviewId", "message"].contains(&key.as_str()))
                } else {
                    v.review_id.is_none() && v.message.is_none() && v.environment_ids.is_none()
                }
        }
        "pr.update" => {
            let v = parse!(goat2_contracts::PullRequestUpdateInput);
            (v.title.is_some()
                || v.body.is_some()
                || v.maintainer_can_modify.is_some()
                || v.base_ref_name.is_some())
                && v.base_ref_name.as_deref().is_none_or(|s| {
                    nonempty(s) && s.len() <= 255 && !s.chars().any(|c| c.is_control() || c == ' ')
                })
                && (v.base_ref_name.is_none()
                    || (v.title.is_none() && v.body.is_none() && v.maintainer_can_modify.is_none()))
                && v.title
                    .as_deref()
                    .is_none_or(|s| nonempty(s) && s.encode_utf16().count() <= 1024)
                && v.body
                    .as_deref()
                    .is_none_or(|s| s.encode_utf16().count() <= 65_536)
        }
        "pr.comment" => body(&parse!(goat2_contracts::PullRequestCommentInput).body),
        "pr.update_comment" => {
            let v = parse!(goat2_contracts::PullRequestCommentUpdateInput);
            use goat2_contracts::PullRequestCommentUpdateKind as Kind;
            nonempty(&v.comment_id)
                && match v.kind {
                    Kind::IssueComment | Kind::ReviewComment => body(&v.body),
                    Kind::DeleteIssueComment | Kind::DeleteReviewComment => v.body.is_empty(),
                }
        }
        "pr.submit_review" => {
            let v = parse!(goat2_contracts::PullRequestSubmitReviewInput);
            v.body.encode_utf16().count() <= 65_536
                && (v.verdict == goat2_contracts::PullRequestReviewVerdict::Approve
                    || !v.body.trim().is_empty()
                    || !v.comments.is_empty())
                && v.expected_head_sha.as_deref().is_none_or(nonempty)
                && v.revision.as_ref().is_none_or(|r| {
                    nonempty(&r.head_sha) && r.base_sha.as_deref().is_none_or(nonempty)
                })
                && v.comments.iter().all(|c| {
                    nonempty(&c.path) && c.old_path.as_deref().is_none_or(nonempty) && body(&c.body)
                })
        }
        "pr.reply_thread" => {
            let v = parse!(goat2_contracts::PullRequestThreadReplyInput);
            nonempty(&v.thread_id) && body(&v.body)
        }
        "pr.set_thread_resolution" => {
            nonempty(&parse!(goat2_contracts::PullRequestThreadResolutionInput).thread_id)
        }
        "pr.set_reaction" => parse!(goat2_contracts::PullRequestReactionInput)
            .subject_id
            .as_deref()
            .is_none_or(nonempty),
        "pr.set_file_viewed" => {
            let value = parse!(goat2_contracts::PullRequestFileViewedInput);
            !value.path.is_empty() && value.path.len() <= 4096
        }
        "pr.reviewer_candidates" => parse!(goat2_contracts::PullRequestReviewerCandidatesInput)
            .query
            .as_deref()
            .is_none_or(|s| nonempty(s) && s.encode_utf16().count() <= 100),
        "pr.request_reviewers" => {
            let v = parse!(goat2_contracts::PullRequestReviewerRequestInput);
            (1..=25).contains(&v.reviewers.len()) && v.reviewers.iter().all(|r| nonempty(&r.id))
        }
        "pr.label_candidates" | "pr.base_candidates" => true,
        "pr.set_labels" => {
            let v = parse!(goat2_contracts::PullRequestLabelChangeInput);
            (1..=25).contains(&v.labels.len()) && v.labels.iter().all(|s| nonempty(s))
        }
        "pr.assignee_candidates" => parse!(goat2_contracts::PullRequestAssigneeCandidatesInput)
            .query
            .as_deref()
            .is_none_or(|s| nonempty(s) && s.encode_utf16().count() <= 100),
        "pr.set_assignees" => {
            let v = parse!(goat2_contracts::PullRequestAssigneeChangeInput);
            (1..=25).contains(&v.assignees.len()) && v.assignees.iter().all(|s| nonempty(s))
        }
        "pr.milestone_candidates" => parse!(goat2_contracts::PullRequestMilestoneCandidatesInput)
            .query
            .as_deref()
            .is_none_or(|s| nonempty(s) && s.encode_utf16().count() <= 100),
        "pr.set_milestone" => {
            let _ = parse!(goat2_contracts::PullRequestMilestoneChangeInput);
            true
        }
        _ => false,
    };
    if ok { Ok(()) } else { Err(invalid()) }
}

fn authorize(
    method: &str,
    input: &Value,
    caps: &PullRequestCapabilities,
    viewer: &PullRequestViewerPermissions,
    merge: Option<&MergeCapabilities>,
) -> Result<(), ForgeHostError> {
    let deny = || ForgeHostError::Precondition(OPERATION_NOT_PERMITTED.into());
    let invalid = || ForgeHostError::InvalidRequest("Invalid pull request write input.".into());
    let input = input.as_object().ok_or_else(invalid)?;
    let includes = |items: &[String], value: &str| items.iter().any(|item| item == value);
    let allowed = match method {
        "pr.run_action" => {
            let action = input
                .get("action")
                .and_then(Value::as_str)
                .ok_or_else(invalid)?;
            // v1 PullRequestService.ts:1667-1681 refuses a head guard on other actions or stacks.
            // A re-run of failed checks is bound to the head the viewer saw (#4156); the helper
            // refuses it without one (apps/forge-helper/src/pr-writes.ts).
            if input.contains_key("headSha")
                && (!matches!(
                    action,
                    "merge"
                        | "enable-auto-merge"
                        | "rerun-failed-checks"
                        | "cancel-workflow-run"
                        | "rerun-all-checks"
                        | "enqueue-merge-queue"
                        | "dequeue-merge-queue"
                        | "dispatch-workflow"
                        | "approve-deployment"
                        | "reject-deployment"
                ) || input.contains_key("stackNumber"))
            {
                return Err(deny());
            }
            if action == "rerun-failed-checks" && !input.contains_key("headSha") {
                return Err(invalid());
            }
            if matches!(
                action,
                "rerun-all-checks" | "enqueue-merge-queue" | "dequeue-merge-queue"
            ) && (!input.contains_key("headSha")
                || input
                    .keys()
                    .any(|key| !["action", "headSha"].contains(&key.as_str())))
            {
                return Err(invalid());
            }
            if matches!(action, "approve-deployment" | "reject-deployment") {
                if !input.contains_key("headSha")
                    || input
                        .get("runId")
                        .and_then(Value::as_u64)
                        .is_none_or(|id| id == 0 || id > 9_007_199_254_740_991)
                    || input
                        .get("environmentIds")
                        .and_then(Value::as_array)
                        .is_none_or(|ids| ids.is_empty() || ids.len() > 30)
                    || input.keys().any(|key| {
                        !["action", "headSha", "runId", "environmentIds", "message"]
                            .contains(&key.as_str())
                    })
                {
                    return Err(invalid());
                }
            } else if action == "cancel-workflow-run" {
                if !input.contains_key("headSha")
                    || input
                        .get("runId")
                        .and_then(Value::as_u64)
                        .is_none_or(|id| id == 0 || id > 9_007_199_254_740_991)
                    || input
                        .keys()
                        .any(|key| !["action", "headSha", "runId"].contains(&key.as_str()))
                {
                    return Err(invalid());
                }
            } else if input.contains_key("runId") {
                return Err(invalid());
            }
            if action == "dispatch-workflow" {
                if !input.contains_key("headSha")
                    || !input.contains_key("workflowId")
                    || !input.contains_key("workflowInputs")
                    || input.keys().any(|key| {
                        !["action", "headSha", "workflowId", "workflowInputs"]
                            .contains(&key.as_str())
                    })
                {
                    return Err(invalid());
                }
            } else if input.contains_key("workflowId") || input.contains_key("workflowInputs") {
                return Err(invalid());
            }
            if !includes(&caps.actions, action) || !includes(&viewer.actions, action) {
                return Err(deny());
            }
            if action == "dismiss-review" && !viewer.request_reviewers {
                return Err(deny());
            }
            if action == "delete-branch" && caps.delete_branch != Some(true) {
                return Err(deny());
            }
            if action == "merge" || action == "enable-auto-merge" {
                let strategy = input
                    .get("mergeMethod")
                    .and_then(Value::as_str)
                    .unwrap_or("merge");
                let available = merge.is_some_and(|m| match strategy {
                    "merge" => m.merge,
                    "squash" => m.squash,
                    "rebase" => m.rebase,
                    "fast-forward" => m.fast_forward == Some(true),
                    _ => false,
                });
                if !available || !includes(&caps.merge_methods, strategy) {
                    return Err(deny());
                }
                if input.get("headSha").is_some()
                    && !caps
                        .expected_head_merge_methods
                        .as_deref()
                        .is_some_and(|v| includes(v, strategy))
                {
                    return Err(deny());
                }
            }
            if action == "update-branch" {
                let strategy = input
                    .get("updateMethod")
                    .and_then(Value::as_str)
                    .unwrap_or("merge");
                if !caps
                    .update_methods
                    .as_deref()
                    .is_some_and(|v| includes(v, strategy))
                    || !viewer
                        .update_methods
                        .as_deref()
                        .is_some_and(|v| includes(v, strategy))
                {
                    return Err(deny());
                }
            }
            if input.contains_key("stackNumber") || input.contains_key("expectedStackHeads") {
                return Err(deny());
            }
            true
        }
        "pr.comment" => caps.comment && viewer.comment,
        "pr.update" => {
            caps.edit.as_ref().is_some_and(|e| e.change_request)
                && viewer.edit_change_request == Some(true)
                && (!input.contains_key("baseRefName")
                    || includes(&viewer.actions, "approve-workflows"))
                && (!input.contains_key("maintainerCanModify")
                    || (caps.edit.as_ref().and_then(|e| e.maintainer_edits) == Some(true)
                        && viewer.maintainer_edits == Some(true)))
        }
        "pr.update_comment" => {
            let deleting = matches!(
                input.get("kind").and_then(Value::as_str),
                Some("delete-issue-comment" | "delete-review-comment")
            );
            viewer.comment
                && if deleting {
                    caps.delete_comment == Some(true)
                } else {
                    caps.edit.as_ref().is_some_and(|e| e.comment)
                }
        }
        "pr.submit_review" => {
            let verdict = input
                .get("verdict")
                .and_then(Value::as_str)
                .ok_or_else(invalid)?;
            let comments = input
                .get("comments")
                .and_then(Value::as_array)
                .ok_or_else(invalid)?;
            if comments
                .iter()
                .any(|comment| comment.get("startPosition").is_some())
                && caps.review.range_comment != Some(true)
            {
                return Err(deny());
            }
            includes(&caps.review.verdicts, verdict)
                && includes(&viewer.verdicts, verdict)
                && (comments.is_empty() || (caps.review.inline_comment && viewer.comment))
        }
        "pr.reply_thread" => caps.review.reply && viewer.comment,
        "pr.set_thread_resolution" => caps.review.resolve && viewer.resolve,
        "pr.set_reaction" => caps.reactions == Some(true) && viewer.comment,
        "pr.set_file_viewed" => caps.viewed_files.as_deref() == Some("host"),
        "pr.reviewer_candidates" => caps.reviewers.list_candidates && viewer.request_reviewers,
        "pr.request_reviewers" => caps.reviewers.request && viewer.request_reviewers,
        "pr.base_candidates" => {
            caps.edit.as_ref().is_some_and(|e| e.change_request)
                && viewer.edit_change_request == Some(true)
                && includes(&viewer.actions, "approve-workflows")
        }
        "pr.label_candidates" | "pr.set_labels" => {
            caps.labels == Some(true) && viewer.labels == Some(true)
        }
        "pr.assignee_candidates" | "pr.set_assignees" => {
            caps.assignees == Some(true) && viewer.assignees == Some(true)
        }
        "pr.milestone_candidates" | "pr.set_milestone" => {
            caps.milestone == Some(true) && viewer.milestone == Some(true)
        }
        _ => return Err(invalid()),
    };
    if allowed { Ok(()) } else { Err(deny()) }
}

#[cfg(test)]
#[path = "pr_writes_tests.rs"]
mod tests;
