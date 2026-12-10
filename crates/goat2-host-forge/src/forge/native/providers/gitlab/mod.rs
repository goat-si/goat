//! Native GitLab backend (Forge-to-Rust Track B Step 3).
//!
//! It answers every forge call the helper's GitLab driver answered (`apps/forge-helper/src/drivers/
//! gitlab.ts` over `packages/v1/source-control-gitlab`), with the same JSON, the same refusals and the
//! same error codes, by talking to GitLab's REST and GraphQL APIs through [ForgeHttpClient] instead of
//! the `glab` CLI. Each answer goes through the host's own helper-answer validation before it leaves.
//! Calls the helper's GitLab driver refused (lists, search, issues, logs, workflow runs, deployments,
//! viewed files, repository parent, spend) stay refused: the trait defaults answer `Unavailable`.
//!
//! No `QuotaGuard`: self-managed GitLab sends no `RateLimit-*` headers unless an administrator turns
//! rate limits on, and a fail-closed guard would refuse every call there. Like the helper, a 429 (or
//! a 403 with an exhausted count) is `rate_limited`.
//!
//! Parity proof: `testkit.rs` replays the fixtures in `tests/fixtures/forge-contract/gitlab/`, which
//! `recorder/record.ts` records from the real TypeScript helper on the same upstream data.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use futures_util::{FutureExt, future::BoxFuture};
use goat2_contracts::PullRequestSummary;
use serde_json::Value;

use super::super::{ForgeHttpClient, ForgeHttpConfig, NativeContext, NativeForgeBackend};
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeError, ForgeOperation, ForgeRead,
    PrReadParams, PullRequestRef, ScopedForgeBackend,
    credentials::{CredentialIdentity, CredentialSource},
};
use crate::secrets::SecretValue;

mod api;
mod checkout;
mod mapping;
mod model;
mod reads;
mod write_input;

mod actions;
mod capabilities;
mod checks;
mod cli_auth;
mod comments;
mod contents;
mod detail;
mod diff;
mod labels;
mod reactions;
mod review;
mod reviewers;
mod status;
mod timeline;

#[cfg(test)]
mod actions_tests;
#[cfg(test)]
mod backend_tests;
#[cfg(test)]
mod cli_auth_tests;
#[cfg(test)]
mod detail_tests;
#[cfg(test)]
mod diff_tests;
#[cfg(test)]
mod testkit;
#[cfg(test)]
mod timeline_tests;
#[cfg(test)]
mod writes_tests;

use api::{GitLabApi, GlError};
use mapping::MrKey;

/// One operation's whole budget (several requests); each request also has the client's timeout.
const OPERATION_TIMEOUT: Duration = Duration::from_secs(120);
/// Distinct GitLab origins with a live client; the oldest is dropped beyond this.
const MAX_CLIENTS: usize = 32;

pub(super) fn build(context: &NativeContext) -> Option<Arc<dyn NativeForgeBackend>> {
    Some(Arc::new(GitLabBackend::new(
        context.http.clone(),
        false,
        context.credential_context.clone(),
    )))
}

/// What every call of one backend shares.
pub(crate) struct Shared {
    config: ForgeHttpConfig,
    /// Tests only: allow a plain-HTTP loopback origin.
    allow_http: bool,
    clients: Mutex<HashMap<String, ForgeHttpClient>>,
    pub(crate) glab: cli_auth::Glab,
    prober: Arc<dyn super::v1_wire::statuses::Prober>,
    /// The host's credential context folder: a call from it is folder-free (reads only).
    credential_context: Option<PathBuf>,
}

impl Shared {
    /// The client for an admitted origin: https only (and http in tests), no path or credentials.
    fn client(&self, origin: &str) -> Result<ForgeHttpClient, ForgeError> {
        let parsed = url::Url::parse(origin).map_err(|_| ForgeError::Unavailable)?;
        let secure = parsed.scheme() == "https" || (self.allow_http && parsed.scheme() == "http");
        if !secure || parsed.origin().ascii_serialization() != origin {
            // An isolated glab defaulted to HTTPS; the helper never changed an admitted HTTP origin.
            return Err(ForgeError::Unavailable);
        }
        let mut clients = self
            .clients
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(client) = clients.get(origin) {
            return Ok(client.clone());
        }
        if clients.len() >= MAX_CLIENTS {
            clients.clear();
        }
        let client = ForgeHttpClient::new(origin, self.config.clone())
            .map_err(|_| ForgeError::Unavailable)?;
        clients.insert(origin.to_owned(), client.clone());
        Ok(client)
    }

    /// The token for a call: the admitted value, or glab's current token for a glab-cli identity.
    async fn token(
        &self,
        identity: &CredentialIdentity,
        value: Option<SecretValue>,
    ) -> Result<SecretValue, ForgeError> {
        match (identity.is_gitlab_cli(), value) {
            (false, Some(value)) => Ok(value),
            (true, None) => cli_auth::materialize(self, identity).await,
            _ => Err(ForgeError::Unavailable),
        }
    }
}

/// One admitted pull request call: the API bound to the credential and the requested key.
pub(crate) struct Call {
    pub api: GitLabApi,
    pub key: MrKey,
    /// The request's folder, as the helper's wire carried it (diff resume cursors are scoped to it).
    pub cwd: String,
}

/// The native GitLab backend.
pub(crate) struct GitLabBackend {
    shared: Arc<Shared>,
}

impl GitLabBackend {
    pub(crate) fn new(
        mut config: ForgeHttpConfig,
        allow_http: bool,
        credential_context: Option<PathBuf>,
    ) -> Self {
        // Reads are capped like the helper's glab children; a bigger page is re-read in parts.
        config.max_body_bytes = config.max_body_bytes.min(api::RAW_LIMIT);
        // glab never retried a read, and each attempt must pass the fence: no transport retries.
        config.read_retries = 0;
        Self {
            shared: Arc::new(Shared {
                config,
                allow_http,
                clients: Mutex::new(HashMap::new()),
                glab: cli_auth::Glab::from_path(),
                prober: Arc::new(super::v1_wire::statuses::SystemProber),
                credential_context,
            }),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_tests(glab: cli_auth::Glab) -> Self {
        Self::for_tests_in(glab, None)
    }

    /// A test backend whose credential context folder is `context`.
    #[cfg(test)]
    pub(crate) fn for_tests_in(glab: cli_auth::Glab, context: Option<PathBuf>) -> Self {
        let mut backend = Self::new(
            ForgeHttpConfig {
                read_retries: 0,
                system_proxy: false,
                ..ForgeHttpConfig::default()
            },
            true,
            context,
        );
        if let Some(shared) = Arc::get_mut(&mut backend.shared) {
            shared.glab = glab;
            shared.prober = Arc::new(super::v1_wire::statuses::NoCli);
        }
        backend
    }
}

/// A glab-cli identity carries no value (the backend reads glab's token); any other needs one.
fn check_value(
    identity: &CredentialIdentity,
    value: Option<&SecretValue>,
) -> Result<(), ForgeError> {
    if identity.is_gitlab_cli() == value.is_some() {
        return Err(ForgeError::Unavailable);
    }
    Ok(())
}

/// The requested pull request, checked as the helper's `parsePullRequestRequest` and `gitlab.ts`
/// `call` did: the host is the credential origin's authority, the repository a plain project path.
fn admit(request: &PullRequestRef, identity: &CredentialIdentity) -> Result<MrKey, ForgeError> {
    // Helper `bad_request` reaches the host as `Transport` (helper/receive.rs).
    if request.cwd.to_str().is_none_or(str::is_empty) {
        return Err(ForgeError::Transport);
    }
    let origin = url::Url::parse(identity.origin()).map_err(|_| ForgeError::Transport)?;
    let authority = match (origin.host_str(), origin.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (Some(host), None) => host.to_owned(),
        _ => return Err(ForgeError::Transport),
    };
    if identity.provider() != "gitlab"
        || !authority.eq_ignore_ascii_case(&request.host)
        || !valid_repository(&request.repository)
    {
        return Err(ForgeError::Transport);
    }
    Ok(MrKey {
        host: request.host.clone(),
        repository: request.repository.clone(),
        number: request.number.get(),
    })
}

/// `gitlab.ts` `repository`: two or more `[A-Za-z0-9_][A-Za-z0-9_.-]*` parts, untrimmed text refused.
fn valid_repository(value: &str) -> bool {
    value == value.trim()
        && value.split('/').count() >= 2
        && value.split('/').all(|part| {
            part != "."
                && part != ".."
                && part.bytes().enumerate().all(|(i, b)| {
                    b.is_ascii_alphanumeric() || b == b'_' || (i > 0 && (b == b'.' || b == b'-'))
                })
                && !part.is_empty()
        })
}

/// A diff read (`pr.diff`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DiffParams {
    pub cursor: Option<String>,
    pub commit: Option<String>,
    pub path: Option<String>,
    /// `(baseSha, headSha)`.
    pub revision: Option<(String, String)>,
}

/// A file contents read (`pr.diff_file_contents`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContentsParams {
    pub commit: Option<String>,
    pub change_type: String,
    pub old_path: String,
    pub new_path: String,
}

/// A read the GitLab driver answers, in helper JSON.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReadOp {
    Summary,
    Detail,
    CheckoutInfo,
    Timeline,
    Diff(DiffParams),
    Contents(ContentsParams),
}

/// Run one read under the operation budget and check the answer like the helper's server did.
pub(crate) async fn read_value(call: &Call, op: &ReadOp) -> Result<Value, ForgeError> {
    let answer = tokio::time::timeout(OPERATION_TIMEOUT, async {
        match op {
            ReadOp::Summary => detail::summary(call).await,
            ReadOp::Detail => detail::detail(call).await,
            ReadOp::CheckoutInfo => capabilities::checkout_info(call).await,
            ReadOp::Timeline => timeline::timeline(call).await,
            ReadOp::Diff(params) => diff::diff(call, params).await,
            ReadOp::Contents(params) => contents::contents(call, params).await,
        }
    })
    .await
    .map_err(|_| ForgeError::Timeout)?
    .map_err(GlError::into_forge)?;
    if mapping::contains_credential(&answer, call.api.token().expose()) {
        return Err(ForgeError::Transport);
    }
    Ok(answer)
}

/// Run one write method on validated input, with the helper server's outcome rules.
pub(crate) async fn write_value(
    call: &Call,
    method: &str,
    input: &model::Obj,
) -> Result<Value, ForgeError> {
    let mutation = write_input::is_mutation(method);
    let outcome = tokio::time::timeout(OPERATION_TIMEOUT, async {
        match method {
            "pr.capabilities" => capabilities::capabilities(call).await,
            "pr.merge_hold" => capabilities::merge_hold(call).await,
            "pr.run_action" => actions::run_action(call, input).await,
            "pr.update" => actions::update(call, input).await,
            "pr.label_candidates" => labels::candidates(call).await,
            "pr.set_labels" => labels::set_labels(call, input).await,
            "pr.comment" => comments::comment(call, input).await,
            "pr.update_comment" => comments::update_comment(call, input).await,
            "pr.reply_thread" => comments::reply_thread(call, input).await,
            "pr.set_thread_resolution" => comments::set_thread_resolution(call, input).await,
            "pr.set_reaction" => reactions::set_reaction(call, input).await,
            "pr.submit_review" => review::submit_review(call, input).await,
            "pr.reviewer_candidates" => reviewers::candidates(call, input).await,
            "pr.request_reviewers" => reviewers::request_reviewers(call, input).await,
            // v1's GitLab provider has no routing identity and GitLab keeps viewed marks in the
            // browser; the helper's adapter refused these (and base candidates) itself.
            _ => Err(GlError::Forge(ForgeError::Unavailable)),
        }
    })
    .await
    .map_err(|_| GlError::Timeout)
    .and_then(|result| result);
    let value = match outcome {
        Ok(value) => value,
        // Any failure after a mutation was invoked may follow an applied first step:
        // the helper answers `result_unknown`, which the host reads as `Transport`.
        Err(GlError::Forge(ForgeError::WritePrecondition)) => {
            return Err(ForgeError::WritePrecondition);
        }
        // The fence refused before any mutating request of this call was written: nothing was
        // applied, so the host may treat it as the credential change it is (as v1_wire does).
        Err(GlError::Forge(ForgeError::Invalidated)) if !call.api.wrote() => {
            return Err(ForgeError::Invalidated);
        }
        Err(_) if mutation => return Err(ForgeError::Transport),
        Err(error) => return Err(error.into_forge()),
    };
    if !write_input::is_write_result(method, &value, &call.key)
        || mapping::contains_credential(&value, call.api.token().expose())
    {
        return Err(ForgeError::Transport);
    }
    Ok(value)
}

/// Convert a helper-shaped read answer as `HelperBackend` does for the same RPC.
pub(crate) fn to_forge_read(
    op: &ReadOp,
    value: Value,
    request: &PullRequestRef,
) -> Result<ForgeRead, ForgeError> {
    match op {
        ReadOp::Summary => {
            crate::forge::protocol::validate_summary(value, request).map(ForgeRead::Summary)
        }
        ReadOp::Detail => crate::forge::protocol::validate_detail(value, request).map(|detail| {
            if detail.assignees.is_some()
                || detail.milestone.is_some()
                || detail.required_contexts.is_some()
                || detail.required_policy.is_some()
            {
                ForgeRead::DetailWithAssignees(Box::new(detail))
            } else {
                ForgeRead::Detail(detail.detail)
            }
        }),
        ReadOp::CheckoutInfo => {
            crate::forge::pr_read_decode::decode_pr_read(&PrReadParams::CheckoutInfo, value)
        }
        ReadOp::Timeline => {
            crate::forge::pr_read_decode::decode_pr_read(&PrReadParams::Timeline, value)
        }
        ReadOp::Diff(params) => crate::forge::pr_read_decode::decode_pr_read(
            &PrReadParams::Diff {
                cursor: params.cursor.clone(),
                commit: params.commit.clone(),
                path: params.path.clone(),
                revision: params.revision.clone(),
            },
            value,
        ),
        ReadOp::Contents(params) => crate::forge::pr_read_decode::decode_pr_read(
            &PrReadParams::Contents {
                commit: params.commit.clone(),
                change_type: params.change_type.clone(),
                old_path: params.old_path.clone(),
                new_path: params.new_path.clone(),
            },
            value,
        ),
    }
}

type Dispatched<T> = Result<BoxFuture<'static, Result<T, ForgeBackendError>>, ForgeBackendError>;

fn boxed(error: ForgeError) -> ForgeBackendError {
    Box::new(error)
}

impl GitLabBackend {
    /// Admit the call synchronously, then run it: the fence first (as the helper's frame write),
    /// then the checkout binding (`checkout.rs`), then the call. The fence is checked again right
    /// before every request (`GitLabApi::with_fence`), so an invalidated credential sends nothing more.
    fn start<T: Send + 'static>(
        &self,
        request: &PullRequestRef,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
        write: bool,
        run: impl FnOnce(Call) -> BoxFuture<'static, Result<T, ForgeError>> + Send + 'static,
    ) -> Dispatched<T> {
        check_value(identity, value).map_err(boxed)?;
        let key = admit(request, identity).map_err(boxed)?;
        let cwd = request.cwd.to_string_lossy().into_owned();
        let folder = request.cwd.clone();
        let shared = Arc::clone(&self.shared);
        let identity = identity.clone();
        let value = value.cloned();
        Ok(async move {
            let result = async {
                fence.run(|| ())?;
                let binding = checkout::Binding {
                    folder,
                    context: shared.credential_context.clone(),
                    key: key.clone(),
                    write,
                };
                binding.check().await?;
                let token = shared.token(&identity, value).await?;
                let client = shared.client(identity.origin())?;
                let call = Call {
                    api: GitLabApi::new(client, token, identity)
                        .with_binding(binding)
                        .with_fence(fence),
                    key,
                    cwd,
                };
                run(call).await
            }
            .await;
            result.map_err(boxed)
        }
        .boxed())
    }

    fn read(
        &self,
        op: ReadOp,
        request: &PullRequestRef,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        let request_ref = request.clone();
        self.start(request, identity, value, fence, false, move |call| {
            async move {
                let value = read_value(&call, &op).await?;
                to_forge_read(&op, value, &request_ref)
            }
            .boxed()
        })
    }
}

#[async_trait]
impl NativeForgeBackend for GitLabBackend {
    fn cli_credential_source(
        &self,
        cwd: PathBuf,
        origin: String,
        account: Option<String>,
    ) -> Option<Arc<dyn CredentialSource>> {
        Some(cli_auth::source(
            Arc::clone(&self.shared),
            cwd,
            origin,
            account,
        ))
    }
}

impl ScopedForgeBackend for GitLabBackend {
    fn dispatch(
        &self,
        _request: &PullRequestRef,
        _context: &ExecutionContext,
        _identity: &CredentialIdentity,
        _value: &SecretValue,
    ) -> Dispatched<PullRequestSummary> {
        Err(boxed(ForgeError::Unavailable))
    }

    fn dispatch_operation(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        match context.operation {
            ForgeOperation::PullRequestSummary => {
                self.read(ReadOp::Summary, request, identity, value, fence)
            }
            ForgeOperation::PullRequestDetail => {
                self.read(ReadOp::Detail, request, identity, value, fence)
            }
            ForgeOperation::ProviderStatus => {
                check_value(identity, value).map_err(boxed)?;
                let shared = Arc::clone(&self.shared);
                let cwd = request.cwd.clone();
                let identity = identity.clone();
                let value = value.cloned();
                Ok(async move {
                    fence.run(|| ()).map_err(boxed)?;
                    let list =
                        status::provider_status(&shared, &cwd, &identity, value, Some(&fence))
                            .await
                            .map_err(boxed)?;
                    crate::forge::protocol::validate_providers(list)
                        .map(ForgeRead::Providers)
                        .map_err(boxed)
                }
                .boxed())
            }
            _ => Err(boxed(ForgeError::Unavailable)),
        }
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
        let op = match params {
            PrReadParams::CheckoutInfo => ReadOp::CheckoutInfo,
            PrReadParams::Timeline => ReadOp::Timeline,
            PrReadParams::Diff {
                cursor,
                commit,
                path,
                revision,
            } => ReadOp::Diff(DiffParams {
                cursor: cursor.clone(),
                commit: commit.clone(),
                path: path.clone(),
                revision: revision.clone(),
            }),
            PrReadParams::Contents {
                commit,
                change_type,
                old_path,
                new_path,
            } => ReadOp::Contents(ContentsParams {
                commit: commit.clone(),
                change_type: change_type.clone(),
                old_path: old_path.clone(),
                new_path: new_path.clone(),
            }),
            // Issues, viewed files, check logs, workflow runs and deployments: the helper's GitLab
            // driver had none of them.
            _ => return Err(boxed(ForgeError::Unavailable)),
        };
        if !matches!(
            (&op, context.operation),
            (
                ReadOp::CheckoutInfo,
                ForgeOperation::PullRequestCheckoutInfo
            ) | (ReadOp::Timeline, ForgeOperation::PullRequestTimeline)
                | (ReadOp::Diff(_), ForgeOperation::PullRequestDiff)
                | (
                    ReadOp::Contents(_),
                    ForgeOperation::PullRequestDiffFileContents
                )
        ) {
            return Err(boxed(ForgeError::Unavailable));
        }
        self.read(op, request, identity, value, fence)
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
        if !write_input::is_known(method) {
            return Err(boxed(ForgeError::BadRequest));
        }
        check_value(identity, value).map_err(boxed)?;
        let input = write_input::admit(method, input).map_err(boxed)?;
        let method = method.to_owned();
        self.start(request, identity, value, fence, true, move |call| {
            async move { write_value(&call, &method, &input).await }.boxed()
        })
    }
}

impl std::fmt::Debug for GitLabBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitLabBackend").finish_non_exhaustive()
    }
}
