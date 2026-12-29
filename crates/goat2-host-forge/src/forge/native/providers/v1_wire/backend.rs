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

use super::super::super::NativeForgeBackend;
use super::super::shared;
use super::rules::{
    WRITE_METHODS, contains_secret, github_only, is_mutation, is_write_method, server_write_checks,
};
use super::{Admitted, WireCall, WireProvider, frames, statuses};
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeError, ForgeOperation, ForgeRead,
    PrReadParams, PullRequestListRef, PullRequestRef, PullRequestSearchRef, RepositoryRef,
    ScopedForgeBackend,
    credentials::CredentialIdentity,
    protocol::validate_summary,
    protocol::{validate_activity, validate_detail, validate_providers},
};
use crate::secrets::SecretValue;

/// The helper's per-call budget (`forge/host/config.rs` `timeout`).
pub(super) const CALL_TIMEOUT: Duration = Duration::from_secs(30);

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
        let credential = Admitted::new(identity.clone(), value.clone()).with_fence(fence.clone());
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
            // The helper answers an aborted mutation result_unknown (server.ts `complete`), which
            // the host reads as Transport: a write may have been applied before the deadline.
            let expired = if is_mutation(method) {
                ForgeError::Transport
            } else {
                ForgeError::Timeout
            };
            tokio::time::timeout(CALL_TIMEOUT, run)
                .await
                .unwrap_or(Err(expired))
                .map_err(|error| Box::new(error) as ForgeBackendError)
        }
        .boxed())
    }
}

fn cwd_of(request_cwd: &std::path::Path) -> Result<String, ForgeError> {
    shared::list_scope::cwd_str(request_cwd).map(str::to_owned)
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
            // The fence refused the first write: nothing was applied.
            ForgeError::Invalidated if !credential.wrote() => ForgeError::Invalidated,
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
    if !matches!(
        operation,
        PrReadParams::CheckoutInfo
            | PrReadParams::Timeline
            | PrReadParams::Diff { .. }
            | PrReadParams::Contents { .. }
    ) {
        return Err(ForgeError::Transport);
    }
    crate::forge::pr_read_decode::decode_pr_read(operation, value)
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
        // Issues are GitHub-only in the helper registry; the other reads are not implemented
        // by either helper adapter. Both answer unavailable.
        if !matches!(
            params,
            PrReadParams::CheckoutInfo
                | PrReadParams::Timeline
                | PrReadParams::Diff { .. }
                | PrReadParams::Contents { .. }
        ) {
            return Err(Box::new(ForgeError::Unavailable));
        }
        let (method, input) = shared::pr_read::pr_read_input(request, params)?;
        let value = admitted_value(identity, value, ForgeError::Unavailable)?;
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
        let (scope_id, scope_hash) = shared::list_scope::list_scope(request, context, identity)?;
        let params = shared::list_scope::list_params(request, &scope_id, false)?;
        let value = admitted_value(identity, value, ForgeError::Unauthenticated)?;
        let request = request.clone();
        self.spawn("pr.list", params, identity, value, fence, move |value| {
            shared::list_scope::decode_list(value, &request, &scope_id, &scope_hash, false)
                .map(ForgeRead::List)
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
