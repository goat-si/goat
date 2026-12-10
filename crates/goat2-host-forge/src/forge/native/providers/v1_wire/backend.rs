//! [WireBackend]: a [WireProvider] behind the host's forge seam.
//!
//! Each dispatch builds the RPC params exactly as `HelperBackend` does (`helper/scoped.rs`,
//! `helper_pr_reads.rs`), runs [WireBackend::rpc] (the provider plus the helper server's rules from
//! `apps/forge-helper/src/server.ts`) and decodes the answer with the host's own validators.

use std::{num::NonZeroU32, path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use futures_util::{FutureExt, future::BoxFuture};
use goat2_contracts::PullRequestSummary;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::super::super::NativeForgeBackend;
use super::{Admitted, WireCall, WireProvider, frames, statuses};
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeError, ForgeOperation, ForgeRead,
    PrReadParams, PullRequestListRef, PullRequestRef, PullRequestSearchRef, RepositoryRef,
    ScopedForgeBackend,
    credentials::CredentialIdentity,
    helper::validate_summary,
    protocol::{validate_activity, validate_detail, validate_providers},
};
use crate::secrets::SecretValue;

/// The helper's per-call budget (`forge/host/config.rs` `timeout`).
pub(super) const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Every PR write method `HelperBackend::dispatch_pr_write` forwards.
const WRITE_METHODS: [&str; 28] = [
    "issue.capabilities",
    "issue.candidates",
    "issue.create",
    "issue.comment",
    "issue.update",
    "issue.state",
    "pr.capabilities",
    "pr.routing_identity",
    "pr.merge_hold",
    "pr.run_action",
    "pr.update",
    "pr.comment",
    "pr.update_comment",
    "pr.submit_review",
    "pr.reply_thread",
    "pr.set_thread_resolution",
    "pr.set_reaction",
    "pr.set_file_viewed",
    "pr.reviewer_candidates",
    "pr.request_reviewers",
    "pr.label_candidates",
    "pr.base_candidates",
    "pr.set_labels",
    "pr.assignee_candidates",
    "pr.set_assignees",
    "pr.milestone_candidates",
    "pr.set_milestone",
    "pr.watch_fingerprints",
];

/// Write methods that read only (`pr-writes.ts` `isMutationMethod`).
const READ_ONLY_WRITES: [&str; 11] = [
    "issue.capabilities",
    "issue.candidates",
    "pr.capabilities",
    "pr.routing_identity",
    "pr.merge_hold",
    "pr.reviewer_candidates",
    "pr.label_candidates",
    "pr.base_candidates",
    "pr.assignee_candidates",
    "pr.milestone_candidates",
    "pr.watch_fingerprints",
];

/// Write methods the helper server refuses as `unavailable` for every provider but GitHub.
fn github_only(method: &str) -> bool {
    method.starts_with("issue.")
        || matches!(
            method,
            "pr.assignee_candidates"
                | "pr.set_assignees"
                | "pr.milestone_candidates"
                | "pr.set_milestone"
                | "pr.watch_fingerprints"
        )
}

/// The helper server's `parseWriteRequest` rules that depend on the provider not being GitHub, and
/// its head-guard rules (shapes are already checked by the host's `pr_writes_validation.rs`).
fn server_write_checks(method: &str, input: &Value) -> Result<(), ForgeError> {
    let has = |key: &str| input.get(key).is_some();
    let nonempty = |key: &str| {
        input
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty() && value.trim() == value)
    };
    let only = |keys: &[&str]| {
        input
            .as_object()
            .is_some_and(|object| object.keys().all(|key| keys.contains(&key.as_str())))
    };
    match method {
        "pr.run_action" => {
            let action = input.get("action").and_then(Value::as_str).unwrap_or("");
            let valid = match action {
                // GitHub-only actions.
                "dismiss-review" | "approve-deployment" | "reject-deployment"
                | "dispatch-workflow" => false,
                "cancel-workflow-run" => {
                    nonempty("headSha")
                        && input.get("runId").is_some_and(Value::is_number)
                        && only(&["action", "headSha", "runId"])
                }
                "rerun-failed-checks" => {
                    nonempty("headSha")
                        && !has("stackNumber")
                        && !has("mergeMethod")
                        && !has("updateMethod")
                        && !has("runId")
                }
                "rerun-all-checks" | "enqueue-merge-queue" | "dequeue-merge-queue" => {
                    nonempty("headSha") && only(&["action", "headSha"])
                }
                _ => !has("runId"),
            };
            if !valid || has("workflowId") || has("workflowInputs") {
                return Err(ForgeError::BadRequest);
            }
            let guarded = matches!(
                action,
                "merge"
                    | "enable-auto-merge"
                    | "rerun-failed-checks"
                    | "cancel-workflow-run"
                    | "rerun-all-checks"
                    | "enqueue-merge-queue"
                    | "dequeue-merge-queue"
            );
            if has("headSha") && (!guarded || has("stackNumber")) {
                return Err(ForgeError::WritePrecondition);
            }
        }
        "pr.update_comment" => {
            if matches!(
                input.get("kind").and_then(Value::as_str),
                Some("delete-issue-comment" | "delete-review-comment")
            ) {
                return Err(ForgeError::BadRequest);
            }
        }
        // v1 refuses revision-specific reviews outside GitHub.
        "pr.submit_review" if has("revision") => return Err(ForgeError::WritePrecondition),
        _ => {}
    }
    Ok(())
}

pub(in super::super) fn is_write_method(method: &str) -> bool {
    WRITE_METHODS.contains(&method)
}

pub(super) fn is_mutation(method: &str) -> bool {
    is_write_method(method) && !READ_ONLY_WRITES.contains(&method)
}

/// True when any string in `value` (key or value) carries the credential (`containsCredential`).
pub(super) fn contains_secret(value: &Value, secret: &SecretValue) -> bool {
    let secret = secret.expose();
    if secret.is_empty() {
        return false;
    }
    match value {
        Value::String(text) => text.contains(secret),
        Value::Array(items) => items.iter().any(|item| contains_secret_str(item, secret)),
        Value::Object(map) => map
            .iter()
            .any(|(key, item)| key.contains(secret) || contains_secret_str(item, secret)),
        _ => false,
    }
}

fn contains_secret_str(value: &Value, secret: &str) -> bool {
    match value {
        Value::String(text) => text.contains(secret),
        Value::Array(items) => items.iter().any(|item| contains_secret_str(item, secret)),
        Value::Object(map) => map
            .iter()
            .any(|(key, item)| key.contains(secret) || contains_secret_str(item, secret)),
        _ => false,
    }
}

/// A native provider behind the router.
pub(in super::super) struct WireBackend<P: WireProvider> {
    provider: Arc<P>,
    /// Runs the other providers' CLI version probes for `forge.providers`.
    prober: Arc<dyn statuses::Prober>,
}

impl<P: WireProvider> std::fmt::Debug for WireBackend<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireBackend")
            .field("kind", &self.provider.kind())
            .finish()
    }
}

type Dispatched<T> = Result<BoxFuture<'static, Result<T, ForgeBackendError>>, ForgeBackendError>;

impl<P: WireProvider> WireBackend<P> {
    pub(super) fn new(provider: Arc<P>) -> Self {
        Self {
            provider,
            prober: Arc::new(statuses::SystemProber),
        }
    }

    /// The same backend with another probe runner (tests: no CLI installed).
    #[cfg(test)]
    pub(super) fn with_prober(provider: Arc<P>, prober: Arc<dyn statuses::Prober>) -> Self {
        Self { provider, prober }
    }

    #[allow(dead_code)]
    pub(in super::super) fn provider(&self) -> &Arc<P> {
        &self.provider
    }

    #[cfg(test)]
    /// One helper RPC with the helper server's rules: write-result checks and the mutation
    /// outcome rule, the diff and list frame bounds, the timeline hunk budget and the credential
    /// echo check. Errors are the host-side codes the helper's answer would have become.
    pub(in super::super) async fn rpc(
        &self,
        method: &str,
        params: Value,
        credential: &Admitted,
    ) -> Result<Value, ForgeError> {
        rpc(
            self.provider.as_ref(),
            self.prober.as_ref(),
            method,
            params,
            credential,
        )
        .await
    }

    fn spawn<T: Send + 'static>(
        &self,
        method: &'static str,
        params: Value,
        identity: &CredentialIdentity,
        value: &SecretValue,
        fence: DispatchFence,
        decode: impl FnOnce(Value) -> Result<T, ForgeError> + Send + 'static,
    ) -> Dispatched<T> {
        let provider = self.provider.clone();
        let prober = self.prober.clone();
        let credential = Admitted::new(identity.clone(), value.clone());
        Ok(async move {
            let run = async {
                // The snapshot must still be current when the first upstream request goes out.
                fence.run(|| ())?;
                let value = rpc(
                    provider.as_ref(),
                    prober.as_ref(),
                    method,
                    params,
                    &credential,
                )
                .await?;
                decode(value)
            };
            tokio::time::timeout(CALL_TIMEOUT, run)
                .await
                .unwrap_or(Err(ForgeError::Timeout))
                .map_err(|error| Box::new(error) as ForgeBackendError)
        }
        .boxed())
    }
}

fn cwd_of(request_cwd: &std::path::Path) -> Result<String, ForgeError> {
    request_cwd
        .to_str()
        .filter(|cwd| !cwd.is_empty())
        .map(str::to_owned)
        .ok_or(ForgeError::Transport)
}

fn admitted_value<'a>(
    identity: &CredentialIdentity,
    value: Option<&'a SecretValue>,
    missing: ForgeError,
) -> Result<&'a SecretValue, ForgeError> {
    if identity.is_gitlab_cli() {
        return Err(ForgeError::Unavailable);
    }
    value.ok_or(missing)
}

/// The PR a params object names (`cwd`, `host`, `repository`, `number`).
pub(super) fn pull_request_of(params: &Value) -> Result<PullRequestRef, ForgeError> {
    let text = |key: &str| {
        params
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or(ForgeError::BadRequest)
    };
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .and_then(|number| u32::try_from(number).ok())
        .and_then(NonZeroU32::new)
        .ok_or(ForgeError::BadRequest)?;
    Ok(PullRequestRef {
        cwd: PathBuf::from(text("cwd")?),
        host: text("host")?,
        repository: text("repository")?,
        number,
    })
}

async fn rpc<P: WireProvider + ?Sized>(
    provider: &P,
    prober: &dyn statuses::Prober,
    method: &str,
    params: Value,
    credential: &Admitted,
) -> Result<Value, ForgeError> {
    // The helper's `bad_request` reaches the host as Transport (helper/receive.rs).
    answer(provider, prober, method, params, credential)
        .await
        .map_err(|error| match error {
            ForgeError::BadRequest => ForgeError::Transport,
            other => other,
        })
}

async fn answer<P: WireProvider + ?Sized>(
    provider: &P,
    prober: &dyn statuses::Prober,
    method: &str,
    params: Value,
    credential: &Admitted,
) -> Result<Value, ForgeError> {
    if is_write_method(method) {
        if github_only(method) {
            return Err(ForgeError::Unavailable);
        }
        server_write_checks(method, &params)?;
        let outcome = provider
            .call(WireCall {
                method,
                params: &params,
                credential,
            })
            .await
            .and_then(|value| {
                let summary_ok = || match value.get("summary") {
                    None => Ok(()),
                    Some(summary) => {
                        validate_summary(summary.clone(), &pull_request_of(&params)?).map(|_| ())
                    }
                };
                if !value.is_object() || contains_secret(&value, credential.value()) {
                    return Err(ForgeError::Transport);
                }
                if method == "pr.run_action" {
                    summary_ok()?;
                }
                Ok(value)
            });
        // Any failure after a mutation was invoked may follow an applied first step: the
        // helper answers result_unknown, which the host reads as Transport (helper/receive.rs).
        return outcome.map_err(|error| match error {
            ForgeError::WritePrecondition => ForgeError::WritePrecondition,
            _ if is_mutation(method) => ForgeError::Transport,
            other => other,
        });
    }
    match method {
        "forge.providers" => {
            let cwd = params.get("cwd").and_then(Value::as_str);
            let own = provider.status(cwd, credential).await?;
            let list = statuses::list_with(prober, provider.kind(), own, cwd).await?;
            // The helper server checks every entry (`isProviderStatus`) as the host does.
            if contains_secret(&list, credential.value())
                || validate_providers(list.clone()).is_err()
            {
                return Err(ForgeError::Transport);
            }
            Ok(list)
        }
        "pr.diff" => {
            let resume = frames::resume_cursor(&params, credential)?;
            let mut upstream = params.clone();
            if let (Some(resume), Some(object)) = (&resume, upstream.as_object_mut()) {
                match &resume.source {
                    Some(source) => {
                        object.insert("cursor".to_owned(), json!(source));
                    }
                    None => {
                        object.remove("cursor");
                    }
                }
            }
            let result = provider
                .call(WireCall {
                    method,
                    params: &upstream,
                    credential,
                })
                .await?;
            if contains_secret(&result, credential.value()) {
                return Err(ForgeError::Transport);
            }
            frames::frame_diff(&params, credential, result, resume.as_ref())
        }
        "pr.timeline" => {
            let mut result = provider
                .call(WireCall {
                    method,
                    params: &params,
                    credential,
                })
                .await?;
            if contains_secret(&result, credential.value()) {
                return Err(ForgeError::Transport);
            }
            frames::bound_review_hunks(&mut result, frames::MAX_REVIEW_HUNKS_JSON_BYTES);
            if frames::frame_bytes(&result)? > frames::MAX_FRAME_LENGTH {
                frames::bound_review_hunks(&mut result, 0);
                if frames::frame_bytes(&result)? > frames::MAX_FRAME_LENGTH {
                    return Err(ForgeError::PayloadTooLarge);
                }
            }
            Ok(result)
        }
        "pr.list" => {
            let result = provider
                .call(WireCall {
                    method,
                    params: &params,
                    credential,
                })
                .await?;
            if contains_secret(&result, credential.value()) {
                return Err(ForgeError::Transport);
            }
            frames::fit_list(&params, result)
        }
        _ => {
            let result = provider
                .call(WireCall {
                    method,
                    params: &params,
                    credential,
                })
                .await?;
            if contains_secret(&result, credential.value()) {
                return Err(ForgeError::Transport);
            }
            if matches!(
                method,
                "issue.get"
                    | "issue.comments"
                    | "issue.search"
                    | "pr.diff_file_contents"
                    | "pr.checkout_info"
                    | "pr.check_log"
                    | "pr.workflow_runs"
                    | "pr.deployments"
            ) && frames::frame_bytes(&result)? > frames::MAX_FRAME_LENGTH
            {
                return Err(ForgeError::PayloadTooLarge);
            }
            Ok(result)
        }
    }
}

/// The host-side decode of a PR read, as `helper_pr_reads.rs` `decode` does it for the reads these
/// providers serve.
fn decode_read(operation: &PrReadParams, value: Value) -> Result<ForgeRead, ForgeError> {
    let decoded = match operation {
        PrReadParams::CheckoutInfo => serde_json::from_value(value).map(ForgeRead::CheckoutInfo),
        PrReadParams::Timeline => serde_json::from_value(value).map(ForgeRead::Timeline),
        PrReadParams::Diff { .. } => serde_json::from_value(value).map(ForgeRead::Diff),
        PrReadParams::Contents { .. } => {
            serde_json::from_value(value).map(ForgeRead::DiffFileContents)
        }
        _ => return Err(ForgeError::Transport),
    }
    .map_err(|_| ForgeError::Transport)?;
    if let ForgeRead::Timeline(activity) = &decoded {
        let comments = activity
            .review_threads
            .iter()
            .flat_map(|thread| &thread.comments)
            .chain(
                activity
                    .overview_threads
                    .iter()
                    .flatten()
                    .flat_map(|thread| &thread.comments),
            );
        let mut used = 0usize;
        for hunk in comments.filter_map(|comment| comment.diff_hunk.as_ref()) {
            let bytes = serde_json::to_string(hunk)
                .map_err(|_| ForgeError::Transport)?
                .len();
            used = used.checked_add(bytes + 96).ok_or(ForgeError::Transport)?;
            if used > frames::MAX_REVIEW_HUNKS_JSON_BYTES {
                return Err(ForgeError::Transport);
            }
        }
    }
    Ok(decoded)
}

#[async_trait]
impl<P: WireProvider> NativeForgeBackend for WireBackend<P> {
    async fn shutdown(&self) {
        self.provider.shutdown().await;
    }
}

impl<P: WireProvider> ScopedForgeBackend for WireBackend<P> {
    fn dispatch_repository_parent(
        &self,
        _request: &RepositoryRef,
        _context: &ExecutionContext,
        _identity: &CredentialIdentity,
        _value: Option<&SecretValue>,
        _fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        // Neither the Azure DevOps nor the Bitbucket helper adapter reads a repository parent.
        Err(Box::new(ForgeError::Unavailable))
    }

    fn dispatch_quota_spend(
        &self,
        _identity: &CredentialIdentity,
        _value: Option<&SecretValue>,
        _fence: DispatchFence,
    ) -> Dispatched<Value> {
        // `quota.spend` counts GitHub requests only (helper/scoped.rs).
        Err(Box::new(ForgeError::Unavailable))
    }

    fn dispatch_search(
        &self,
        _request: &PullRequestSearchRef,
        _context: &ExecutionContext,
        _identity: &CredentialIdentity,
        _value: Option<&SecretValue>,
        _fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        // Neither helper adapter implements `searchPullRequests` (the registry answers unavailable).
        Err(Box::new(ForgeError::Unavailable))
    }

    fn dispatch(
        &self,
        _request: &PullRequestRef,
        _context: &ExecutionContext,
        _identity: &CredentialIdentity,
        _value: &SecretValue,
    ) -> Dispatched<PullRequestSummary> {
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
    ) -> Dispatched<Value> {
        let Some(method) = WRITE_METHODS.iter().copied().find(|known| *known == method) else {
            return Err(Box::new(ForgeError::BadRequest));
        };
        let cwd = cwd_of(&request.cwd)?;
        let value = admitted_value(identity, value, ForgeError::Unavailable)?;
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
        self.spawn(method, Value::Object(params), identity, value, fence, Ok)
    }

    fn dispatch_pr_read(
        &self,
        request: &PullRequestRef,
        params: &PrReadParams,
        _context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        let cwd = cwd_of(&request.cwd)?;
        let value = admitted_value(identity, value, ForgeError::Unavailable)?;
        let mut input = json!({"cwd": cwd, "host": request.host, "repository": request.repository, "number": request.number.get()});
        let method = match params {
            PrReadParams::CheckoutInfo => "pr.checkout_info",
            PrReadParams::Timeline => "pr.timeline",
            PrReadParams::Diff {
                cursor,
                commit,
                path,
                revision,
            } => {
                if let Some(v) = cursor {
                    input["cursor"] = json!(v);
                }
                if let Some(v) = commit {
                    input["commit"] = json!(v);
                }
                if let Some(v) = path {
                    input["path"] = json!(v);
                }
                if let Some((base, head)) = revision {
                    input["revision"] = json!({"baseSha": base, "headSha": head});
                }
                "pr.diff"
            }
            PrReadParams::Contents {
                commit,
                change_type,
                old_path,
                new_path,
            } => {
                if let Some(v) = commit {
                    input["commit"] = json!(v);
                }
                input["changeType"] = json!(change_type);
                input["oldPath"] = json!(old_path);
                input["newPath"] = json!(new_path);
                "pr.diff_file_contents"
            }
            // Issues are GitHub-only in the helper registry; the other reads are not implemented
            // by either helper adapter. Both answer unavailable.
            PrReadParams::Issue
            | PrReadParams::IssueComments { .. }
            | PrReadParams::IssueSearch { .. }
            | PrReadParams::ViewedFiles
            | PrReadParams::CheckLog { .. }
            | PrReadParams::WorkflowRuns { .. }
            | PrReadParams::Deployments => return Err(Box::new(ForgeError::Unavailable)),
        };
        let operation = params.clone();
        self.spawn(method, input, identity, value, fence, move |value| {
            decode_read(&operation, value)
        })
    }

    fn dispatch_list(
        &self,
        request: &PullRequestListRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        let cwd = cwd_of(&request.cwd)?;
        let scope_bytes = serde_json::to_vec(&json!([
            context.execution,
            request.host.to_ascii_lowercase(),
            request.repository.to_ascii_lowercase(),
            identity.provider(),
            identity.origin(),
            identity.account(),
            identity.source_fingerprint(),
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
        let value = admitted_value(identity, value, ForgeError::Unauthenticated)?;
        let mut params = json!({"cwd": cwd, "host": request.host, "repository": request.repository, "scopeId": scope_id, "state": request.state, "involvement": request.involvement, "limit": request.limit});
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
        let request = request.clone();
        self.spawn("pr.list", params, identity, value, fence, move |value| {
            validate_list(value, &request, &scope_id, &scope_hash)
        })
    }

    fn dispatch_operation(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        let cwd = cwd_of(&request.cwd)?;
        let value = admitted_value(identity, value, ForgeError::Unavailable)?;
        let pull_request = json!({"cwd": cwd, "host": request.host, "repository": request.repository, "number": request.number.get()});
        let target = request.clone();
        match context.operation {
            ForgeOperation::PullRequestSummary => self.spawn(
                "pr.get",
                pull_request,
                identity,
                value,
                fence,
                move |value| validate_summary(value, &target).map(ForgeRead::Summary),
            ),
            ForgeOperation::PullRequestDetail => self.spawn(
                "pr.detail",
                pull_request,
                identity,
                value,
                fence,
                move |value| {
                    validate_detail(value, &target).map(|detail| {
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
                },
            ),
            ForgeOperation::PullRequestActivity => self.spawn(
                "pr.activity",
                pull_request,
                identity,
                value,
                fence,
                |value| validate_activity(value).map(ForgeRead::Activity),
            ),
            ForgeOperation::ProviderStatus => self.spawn(
                "forge.providers",
                json!({"cwd": cwd}),
                identity,
                value,
                fence,
                |value| validate_providers(value).map(ForgeRead::Providers),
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
            | ForgeOperation::PullRequestDiffFileContents => Err(Box::new(ForgeError::Unavailable)),
        }
    }
}

/// `HelperBackend::dispatch_list`'s checks of a list page, for a provider that is not GitHub.
fn validate_list(
    value: Value,
    request: &PullRequestListRef,
    scope_id: &str,
    scope_hash: &str,
) -> Result<ForgeRead, ForgeError> {
    let page: goat2_contracts::PullRequestListResult =
        serde_json::from_value(value.clone()).map_err(|_| ForgeError::Transport)?;
    if page.scope_id != scope_id
        || page.host != request.host
        || page.repository != request.repository
        || page.items.len() > usize::from(request.limit)
        // Server-filtered fields are GitHub's alone.
        || page.server_filtered_fields.is_some()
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
            .and_then(NonZeroU32::new)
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
}
