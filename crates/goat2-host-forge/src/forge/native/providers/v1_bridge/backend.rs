//! [V1Backend]: one ported v1 provider served the way the forge helper served it. Admission and
//! request shapes follow `helper/scoped.rs` and `helper_pr_reads.rs`; the answer rules follow
//! `apps/forge-helper/src/server.ts` (frame bounds, credential scan) and the host-side decoders
//! the helper's answers passed through.

use std::{num::NonZeroU32, sync::Arc, time::Duration};

use async_trait::async_trait;
use futures_util::{FutureExt, future::BoxFuture};
use goat2_contracts::PullRequestSummary;
use serde_json::{Value, json};

use super::{
    Call, Clock, ContentsInput, DiffInput, ProviderKind, V1Error, V1Provider,
    admission::{self, Scope},
    checkout, contents,
    credential_guard::contains_credential,
    diff,
    list_scope::list_scope,
    mapping, timeline, write_rules, writes,
};
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeError, ForgeOperation, ForgeRead,
    PrReadParams, PullRequestListRef, PullRequestRef, ScopedForgeBackend,
    credentials::{CredentialError, CredentialIdentity},
    native::NativeForgeBackend,
    protocol::{ForgeProviderStatus, PullRequestDetail},
};
use crate::secrets::SecretValue;

/// The helper's per-call deadline (`forge/host/config.rs` `HelperConfig.timeout`).
const DEADLINE: Duration = Duration::from_secs(30);
/// `apps/forge-helper/src/protocol.ts` `MAX_FRAME_LENGTH`.
pub(super) const MAX_FRAME_LENGTH: usize = 1_048_576;

type Dispatched<T> = Result<BoxFuture<'static, Result<T, ForgeBackendError>>, ForgeBackendError>;

/// A ported v1 provider behind [NativeForgeBackend].
pub(crate) struct V1Backend<P> {
    provider: Arc<P>,
    clock: Clock,
    deadline: Duration,
    prober: Arc<dyn super::super::v1_wire::statuses::Prober>,
}

/// The native backend for `provider`.
pub(crate) fn backend<P: V1Provider>(provider: P, clock: Clock) -> Arc<dyn NativeForgeBackend> {
    Arc::new(V1Backend::new(provider, clock))
}

/// How a provider failure reaches the host: the driver's own mapping for v1 failures.
pub(super) fn forge_error<P: V1Provider>(provider: &P, error: V1Error, list: bool) -> ForgeError {
    match error {
        V1Error::Provider(failure) => provider.forge_error(failure, list),
        V1Error::Forge(error) => error,
    }
}

/// True when the helper would have had to send more than one frame for this answer.
pub(super) fn exceeds_frame(result: &Value) -> Result<bool, ForgeError> {
    let frame = json!({"id": 9_007_199_254_740_991_u64, "result": result});
    Ok(serde_json::to_vec(&frame)
        .map_err(|_| ForgeError::Transport)?
        .len()
        > MAX_FRAME_LENGTH)
}

/// `registry.ts` `unavailable(kind, label)`.
fn unavailable_status(kind: ProviderKind) -> Value {
    json!({"kind": kind.slug(), "label": label(kind), "status": "missing", "version": null,
        "installHint": "Provider unavailable.", "detail": "Provider unavailable.",
        "auth": {"status": "unknown", "account": null, "host": null, "detail": null}})
}

fn label(kind: ProviderKind) -> &'static str {
    match kind {
        ProviderKind::Forgejo => "Forgejo / Gitea",
        ProviderKind::Gitcafe => "GitCafe",
        ProviderKind::CursorOrigin => "Cursor Origin",
    }
}

fn host_of(origin: &str) -> Option<String> {
    let url = url::Url::parse(origin).ok()?;
    let name = url.host_str()?.to_ascii_lowercase();
    Some(match url.port() {
        Some(port) => format!("{name}:{port}"),
        None => name,
    })
}

/// The host-side summary decode (`protocol::validate_summary`): the closed DTO for this request.
pub(super) fn decode_summary(
    value: Value,
    request: &PullRequestRef,
) -> Result<PullRequestSummary, ForgeError> {
    let summary: PullRequestSummary =
        serde_json::from_value(value).map_err(|_| ForgeError::Transport)?;
    if summary.host != request.host
        || summary.repository != request.repository
        || summary.number != request.number
    {
        return Err(ForgeError::Transport);
    }
    Ok(summary)
}

impl<P: V1Provider> V1Backend<P> {
    pub(crate) fn new(provider: P, clock: Clock) -> Self {
        Self {
            provider: Arc::new(provider),
            clock,
            deadline: DEADLINE,
            #[cfg(not(test))]
            prober: Arc::new(super::super::v1_wire::statuses::SystemProber),
            #[cfg(test)]
            prober: Arc::new(super::super::v1_wire::statuses::NoCli),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_prober(
        mut self,
        prober: Arc<dyn super::super::v1_wire::statuses::Prober>,
    ) -> Self {
        self.prober = prober;
        self
    }

    #[cfg(test)]
    pub(crate) fn provider(&self) -> &P {
        &self.provider
    }

    fn boxed<T: Send + 'static>(
        &self,
        work: impl std::future::Future<Output = Result<T, ForgeError>> + Send + 'static,
    ) -> BoxFuture<'static, Result<T, ForgeBackendError>> {
        let deadline = self.deadline;
        async move {
            tokio::time::timeout(deadline, work)
                .await
                .unwrap_or(Err(ForgeError::Timeout))
                .map_err(|error| Box::new(error) as ForgeBackendError)
        }
        .boxed()
    }

    fn call(
        &self,
        request: &PullRequestRef,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
        missing: ForgeError,
    ) -> Result<Call, ForgeError> {
        admission::admit(
            self.provider.as_ref(),
            &self.clock,
            Scope {
                cwd: &request.cwd,
                host: &request.host,
                repository: Some(&request.repository),
            },
            identity,
            value,
            fence,
            missing,
        )
    }

    /// The helper's `forge.providers` for this kind (`registry.ts:330-347`).
    fn status(
        &self,
        request: &PullRequestRef,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        let cwd = request
            .cwd
            .to_str()
            .filter(|cwd| !cwd.is_empty())
            .ok_or(ForgeError::Transport)?
            .to_owned();
        if identity.is_gitlab_cli() {
            return Err(Box::new(ForgeError::Unavailable));
        }
        let value = value.ok_or(ForgeError::Unavailable)?;
        let kind = self.provider.kind();
        let call = (identity.provider() == kind.slug()).then(|| Call {
            host: host_of(identity.origin()).unwrap_or_default(),
            repository: String::new(),
            origin: identity.origin().to_owned(),
            token: value.clone(),
            identity: Some(identity.clone()),
            fence: Some(fence),
            clock: self.clock.clone(),
        });
        let provider = self.provider.clone();
        let token = value.clone();
        let prober = self.prober.clone();
        Ok(self.boxed(async move {
            let status = match provider.status(&cwd, call.as_ref()).await {
                Ok(status) if status.get("kind").and_then(Value::as_str) == Some(kind.slug()) => {
                    status
                }
                Ok(_) => unavailable_status(kind),
                Err(error) => match forge_error(provider.as_ref(), error, false) {
                    error @ (ForgeError::RateLimited { .. } | ForgeError::Cancelled) => {
                        return Err(error);
                    }
                    _ => unavailable_status(kind),
                },
            };
            let native_kind = crate::forge::native::NativeProvider::from_slug(kind.slug())
                .ok_or(ForgeError::Transport)?;
            let list = super::super::v1_wire::statuses::list_with(
                prober.as_ref(),
                native_kind,
                status,
                Some(&cwd),
            )
            .await?;
            if contains_credential(&list, token.expose()) {
                return Err(ForgeError::Transport);
            }
            serde_json::from_value::<Vec<ForgeProviderStatus>>(list)
                .map(ForgeRead::Providers)
                .map_err(|_| ForgeError::Transport)
        }))
    }
}

#[async_trait]
impl<P: V1Provider> NativeForgeBackend for V1Backend<P> {
    /// The helper's `forgejo_token_account` (`helper/backend.rs:91-138`) without the helper: the
    /// account a Forgejo/Gitea token belongs to, read with that token alone.
    async fn token_account(
        &self,
        origin: &str,
        token: &SecretValue,
    ) -> Option<Result<String, CredentialError>> {
        if self.provider.kind() != ProviderKind::Forgejo {
            return None;
        }
        let parsed = url::Url::parse(origin).ok();
        let valid = parsed.as_ref().is_some_and(|url| {
            matches!(url.scheme(), "http" | "https") && url.origin().ascii_serialization() == origin
        }) && !token.expose().is_empty()
            && token.expose().bytes().all(|b| (0x21..=0x7e).contains(&b));
        let Some(host) = host_of(origin).filter(|_| valid) else {
            return Some(Err(CredentialError::Invalid));
        };
        let call = Call {
            host,
            repository: String::new(),
            origin: origin.to_owned(),
            token: token.clone(),
            identity: None,
            fence: None,
            clock: self.clock.clone(),
        };
        let read = tokio::time::timeout(self.deadline, self.provider.viewer(&call)).await;
        Some(match read {
            Ok(Ok(account)) if !account.trim().is_empty() && !account.contains(token.expose()) => {
                Ok(account)
            }
            _ => Err(CredentialError::Unavailable),
        })
    }
}

impl<P: V1Provider> ScopedForgeBackend for V1Backend<P> {
    fn dispatch(
        &self,
        _request: &PullRequestRef,
        _context: &ExecutionContext,
        _identity: &CredentialIdentity,
        _value: &SecretValue,
    ) -> Dispatched<PullRequestSummary> {
        Err(Box::new(ForgeError::Unavailable))
    }

    fn dispatch_operation(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        let detail = match context.operation {
            ForgeOperation::ProviderStatus => {
                return self.status(request, identity, value, fence);
            }
            ForgeOperation::PullRequestSummary => false,
            ForgeOperation::PullRequestDetail => true,
            _ => return Err(Box::new(ForgeError::Unavailable)),
        };
        let call = self.call(request, identity, value, fence, ForgeError::Unavailable)?;
        let provider = self.provider.clone();
        let request = request.clone();
        Ok(self.boxed(async move {
            let number = request.number.get();
            let map = |error| forge_error(provider.as_ref(), error, false);
            let value = if detail {
                provider.change_request(&call, number).await.map_err(map)?
            } else {
                if !provider.supports(super::Optional::Summary) {
                    return Err(ForgeError::Unavailable);
                }
                provider.summary(&call, number).await.map_err(map)?
            };
            // GitCafe's driver checks the link on writes only (gitcafe.ts:39-46,58-65).
            if provider.kind() != ProviderKind::Gitcafe {
                let url = value.get("url").and_then(Value::as_str).unwrap_or_default();
                provider.check_link(&call.origin, &request.repository, number, url)?;
            }
            let now = call.now_iso();
            let (host, repository) = (&request.host, &request.repository);
            let shaped = if detail {
                mapping::to_detail(host, repository, number, &value, &now)?
            } else {
                mapping::to_summary(host, repository, number, &value, &now)?
            };
            if contains_credential(&shaped, call.token.expose()) {
                return Err(ForgeError::Transport);
            }
            if detail {
                let detail: PullRequestDetail =
                    serde_json::from_value(shaped).map_err(|_| ForgeError::Transport)?;
                decode_summary(
                    serde_json::to_value(&detail.summary).map_err(|_| ForgeError::Transport)?,
                    &request,
                )?;
                Ok(ForgeRead::Detail(detail))
            } else {
                decode_summary(shaped, &request).map(ForgeRead::Summary)
            }
        }))
    }

    fn dispatch_pr_read(
        &self,
        request: &PullRequestRef,
        params: &PrReadParams,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        if !matches!(
            params,
            PrReadParams::CheckoutInfo
                | PrReadParams::Timeline
                | PrReadParams::Diff { .. }
                | PrReadParams::Contents { .. }
        ) || context.operation != read_operation(params)
        {
            return Err(Box::new(ForgeError::Unavailable));
        }
        let frame_input = diff_frame_input(request, params, identity)?;
        let call = self.call(request, identity, value, fence, ForgeError::Unavailable)?;
        let provider = self.provider.clone();
        let number = request.number;
        let params = params.clone();
        Ok(self.boxed(async move {
            let map = |error| forge_error(provider.as_ref(), error, false);
            let read = read(provider.as_ref(), &call, number, &params, &frame_input)
                .await
                .map_err(map)?;
            if contains_credential(
                &serde_json::to_value(&read).map_err(|_| ForgeError::Transport)?,
                call.token.expose(),
            ) {
                return Err(ForgeError::Transport);
            }
            Ok(read)
        }))
    }

    fn dispatch_list(
        &self,
        request: &PullRequestListRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        if request.cwd.to_str().is_none_or(str::is_empty) {
            return Err(Box::new(ForgeError::Transport));
        }
        let (scope_id, scope_hash) = list_scope(request, context, identity)?;
        let pull = PullRequestRef {
            cwd: request.cwd.clone(),
            host: request.host.clone(),
            repository: request.repository.clone(),
            number: NonZeroU32::MIN,
        };
        let call = self.call(&pull, identity, value, fence, ForgeError::Unauthenticated)?;
        let provider = self.provider.clone();
        let request = request.clone();
        Ok(self.boxed(async move {
            let page = provider.list(&call, &request, &scope_id).await?;
            super::list_answer::validate(page, &request, &scope_id, &scope_hash, &call)
                .map(ForgeRead::List)
        }))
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
        if !write_rules::WRITE_METHODS.contains(&method) {
            return Err(Box::new(ForgeError::BadRequest));
        }
        if request.cwd.to_str().is_none_or(str::is_empty) {
            return Err(Box::new(ForgeError::Transport));
        }
        if identity.is_gitlab_cli() {
            return Err(Box::new(ForgeError::Unavailable));
        }
        let value = value.ok_or(ForgeError::Unavailable)?;
        let object = input.as_object().ok_or(ForgeError::BadRequest)?;
        if [
            "cwd",
            "host",
            "repository",
            "number",
            "credential",
            "pauses",
        ]
        .iter()
        .any(|key| object.contains_key(*key))
        {
            return Err(Box::new(ForgeError::BadRequest));
        }
        let input = write_rules::parse_write_input(identity.provider(), method, input)?;
        if method.starts_with("issue.")
            || matches!(
                method,
                "pr.assignee_candidates"
                    | "pr.set_assignees"
                    | "pr.milestone_candidates"
                    | "pr.set_milestone"
                    | "pr.watch_fingerprints"
            )
        {
            // server.ts:331-332: GitHub-only methods for any other credential provider.
            return Err(Box::new(ForgeError::Unavailable));
        }
        let call = self.call(
            request,
            identity,
            Some(value),
            fence,
            ForgeError::Unavailable,
        )?;
        let provider = self.provider.clone();
        let request = request.clone();
        let method = method.to_owned();
        Ok(self.boxed(async move {
            writes::write(provider.as_ref(), &call, &request, &method, &input).await
        }))
    }
}

fn read_operation(params: &PrReadParams) -> ForgeOperation {
    match params {
        PrReadParams::CheckoutInfo => ForgeOperation::PullRequestCheckoutInfo,
        PrReadParams::Timeline => ForgeOperation::PullRequestTimeline,
        PrReadParams::Diff { .. } | PrReadParams::DiffBatch { .. } => {
            ForgeOperation::PullRequestDiff
        }
        PrReadParams::Contents { .. } => ForgeOperation::PullRequestDiffFileContents,
        PrReadParams::Issue => ForgeOperation::IssueGet,
        PrReadParams::IssueComments { .. } => ForgeOperation::IssueComments,
        PrReadParams::IssueSearch { .. } => ForgeOperation::IssueSearch,
        PrReadParams::ViewedFiles => ForgeOperation::PullRequestViewedFiles,
        PrReadParams::CheckLog { .. } => ForgeOperation::PullRequestCheckLog,
        PrReadParams::WorkflowRuns { .. } | PrReadParams::BuildArtifacts { .. } => {
            ForgeOperation::PullRequestWorkflowRuns
        }
        PrReadParams::Deployments => ForgeOperation::PullRequestDeployments,
    }
}

/// The helper request a diff resume cursor is scoped to (`helper_pr_reads.rs` `input_for` +
/// the credential object of `dispatch`, without its value).
fn diff_frame_input(
    request: &PullRequestRef,
    params: &PrReadParams,
    identity: &CredentialIdentity,
) -> Result<Value, ForgeError> {
    let cwd = request
        .cwd
        .to_str()
        .filter(|cwd| !cwd.is_empty())
        .ok_or(ForgeError::Transport)?;
    let mut input = json!({"cwd": cwd, "host": request.host, "repository": request.repository,
        "number": request.number.get()});
    if let PrReadParams::Diff {
        cursor,
        commit,
        path,
        revision,
    } = params
    {
        if let Some(value) = cursor {
            input["cursor"] = json!(value);
        }
        if let Some(value) = commit {
            input["commit"] = json!(value);
        }
        if let Some(value) = path {
            input["path"] = json!(value);
        }
        if let Some((base, head)) = revision {
            input["revision"] = json!({"baseSha": base, "headSha": head});
        }
    }
    let mut credential = json!({"provider": identity.provider(), "origin": identity.origin(),
        "account": identity.account(), "sourceFingerprint": identity.source_fingerprint()});
    if let Some(kind) = identity.secret_kind() {
        credential["secretKind"] = serde_json::to_value(kind).map_err(|_| ForgeError::Transport)?;
    }
    if let Some((id, generation)) = identity.configured() {
        credential["credentialId"] = json!(id.as_str());
        credential["generation"] = json!(generation);
    }
    input["credential"] = credential;
    Ok(input)
}

/// One admitted PR read (`pr-reads.ts`), bounded like `server.ts` and decoded like
/// `helper_pr_reads.rs` `decode`.
async fn read<P: V1Provider>(
    provider: &P,
    call: &Call,
    number: NonZeroU32,
    params: &PrReadParams,
    frame_input: &Value,
) -> Result<ForgeRead, V1Error> {
    let decode_err = |_| ForgeError::Transport;
    Ok(match params {
        PrReadParams::CheckoutInfo => {
            ForgeRead::CheckoutInfo(checkout::checkout(provider, call, number).await?)
        }
        PrReadParams::Timeline => {
            let mut activity = timeline::timeline(provider, call, number.get()).await?;
            if exceeds_frame(&activity)? {
                timeline::bound_review_hunks(&mut activity)?;
                if exceeds_frame(&activity)? {
                    return Err(ForgeError::PayloadTooLarge.into());
                }
            }
            check_hunk_budget(&activity)?;
            ForgeRead::Timeline(serde_json::from_value(activity).map_err(decode_err)?)
        }
        PrReadParams::Diff {
            cursor,
            commit,
            path,
            revision,
        } => {
            let input = DiffInput {
                number: number.get(),
                cursor: cursor.clone(),
                commit: commit.clone(),
                path: path.clone(),
                revision: revision
                    .as_ref()
                    .map(|(base, head)| (Some(base.clone()), head.clone())),
            };
            let result = diff::diff(provider, call, &input, frame_input).await?;
            ForgeRead::Diff(serde_json::from_value(result).map_err(decode_err)?)
        }
        PrReadParams::Contents {
            commit,
            change_type,
            old_path,
            new_path,
        } => {
            let input = ContentsInput {
                number: number.get(),
                commit: commit.clone(),
                change_type: change_type.clone(),
                old_path: old_path.clone(),
                new_path: new_path.clone(),
            };
            let result = contents::contents(provider, call, &input).await?;
            if exceeds_frame(&result)? {
                return Err(ForgeError::PayloadTooLarge.into());
            }
            ForgeRead::DiffFileContents(serde_json::from_value(result).map_err(decode_err)?)
        }
        _ => return Err(ForgeError::Unavailable.into()),
    })
}

/// `helper_pr_reads.rs` `decode`: review hunks within 128 KiB, 96 bytes of overhead each.
fn check_hunk_budget(activity: &Value) -> Result<(), ForgeError> {
    let threads = ["reviewThreads", "overviewThreads"]
        .into_iter()
        .filter_map(|key| activity.get(key).and_then(Value::as_array))
        .flatten();
    let mut used = 0usize;
    for comment in threads
        .filter_map(|thread| thread.get("comments").and_then(Value::as_array))
        .flatten()
    {
        if let Some(hunk) = comment.get("diffHunk").filter(|hunk| !hunk.is_null()) {
            let bytes = serde_json::to_string(hunk)
                .map_err(|_| ForgeError::Transport)?
                .len();
            used = used.checked_add(bytes + 96).ok_or(ForgeError::Transport)?;
            if used > 128 * 1024 {
                return Err(ForgeError::Transport);
            }
        }
    }
    Ok(())
}
