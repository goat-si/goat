//! [GitHubBackend]: the native GitHub provider behind `RouterForgeBackend`.
//!
//! Each `ScopedForgeBackend` dispatch builds the helper method and params exactly as
//! `HelperBackend` built its frame ([super::wire]), pins the admitted credential to the request's
//! host ([super::api::bind]), runs the method's handler ([super::rpc]) and checks the answer as
//! `HelperBackend` checked the helper's reply.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use goat2_contracts::PullRequestSummary;
use goat2_engine_api::spawn_guard::NoConsoleWindow;
use serde_json::Value;

use super::api::{bind, normalize_destination};
use super::transport::{Clock, Ctx, GhSocketProbe, GhVersionProbe, Shared, system_clock};
use super::{rpc, wire};
use crate::forge::credentials::CredentialIdentity;
use crate::forge::fenced_starts;
use crate::forge::native::{ForgeHttpConfig, NativeContext, NativeForgeBackend};
use crate::forge::quota::{QuotaBucket, QuotaReport, QuotaSeen, Refusal};
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeError, ForgeOperation, ForgeRead,
    PrReadParams, PullRequestListRef, PullRequestRef, PullRequestSearchRef, RepositoryRef,
    ScopedForgeBackend,
};
use crate::secrets::SecretValue;

const MAX_IDENTITIES: usize = 64;

type Dispatched<T> = Result<BoxFuture<'static, Result<T, ForgeBackendError>>, ForgeBackendError>;

/// The native GitHub provider.
pub(crate) struct GitHubBackend {
    shared: Arc<Shared>,
    /// Credentials this backend has served, by policy scope, for the quota report.
    identities: std::sync::Mutex<Vec<(String, String, CredentialIdentity)>>,
}

impl std::fmt::Debug for GitHubBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitHubBackend").finish_non_exhaustive()
    }
}

/// What gh says to `args` within `limit`. None when it did not run or took longer.
async fn gh_answer(
    args: &[&str],
    cwd: Option<&std::path::Path>,
    env: &[(&str, &str)],
    limit: Duration,
) -> Option<std::process::Output> {
    let configure = |command: &mut std::process::Command| {
        command
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .envs(env.iter().copied())
            .no_console_window();
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
    };
    if !fenced_starts::is_on() {
        let mut command = std::process::Command::new("gh");
        command.no_console_window();
        configure(&mut command);
        let mut command = tokio::process::Command::from(command);
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        let output = goat2_engine_api::spawn_guard::tokio_output(&mut command);
        return tokio::time::timeout(limit, output).await.ok()?.ok();
    }
    let folder = cwd.map_or_else(fenced_starts::anywhere, std::path::Path::to_path_buf);
    let program = std::path::Path::new("gh");
    let no_plain_start = |_: &mut tokio::process::Command| {
        Err(std::io::Error::other("the Vault fence went off meanwhile"))
    };
    let started = fenced_starts::start(program, &folder, &[], false, configure, no_plain_start)
        .await
        .ok()?
        .ignore_errors();
    let output = tokio::time::timeout(limit, started.child.wait_with_output());
    output.await.ok()?.ok()
}

/// `gh --version` through the process boundary: no environment credential or gh auth is read.
fn gh_version_probe() -> GhVersionProbe {
    Arc::new(|cwd: Option<std::path::PathBuf>| {
        async move {
            let cwd = cwd.filter(|cwd| cwd.is_dir());
            let output =
                gh_answer(&["--version"], cwd.as_deref(), &[], Duration::from_secs(5)).await?;
            if !output.status.success() {
                return None;
            }
            let mut stdout = output.stdout;
            stdout.truncate(8_000);
            Some(String::from_utf8_lossy(&stdout).into_owned())
        }
        .boxed()
    })
}

/// `gh config get http_unix_socket` (helper `noReplayGitHubHttpLayer`): a missing gh, a failure or
/// an empty answer means no socket.
fn gh_socket_probe() -> GhSocketProbe {
    Arc::new(|| {
        async {
            let args = ["config", "get", "http_unix_socket"];
            let limit = Duration::from_secs(10);
            match gh_answer(&args, None, &[("GH_DEBUG", "")], limit).await {
                Some(output) if output.status.success() => {
                    !String::from_utf8_lossy(&output.stdout).trim().is_empty()
                }
                _ => false,
            }
        }
        .boxed()
    })
}

impl GitHubBackend {
    pub fn new(context: &NativeContext) -> Self {
        Self::with_parts(
            context.http.clone(),
            None,
            system_clock,
            gh_version_probe(),
            gh_socket_probe(),
        )
    }

    /// Tests: every request to `origin`, a fixed clock and scripted gh probes.
    pub fn with_parts(
        config: ForgeHttpConfig,
        origin_override: Option<String>,
        clock: Clock,
        gh_version: GhVersionProbe,
        gh_socket: GhSocketProbe,
    ) -> Self {
        Self {
            shared: Arc::new(Shared::new(
                config,
                origin_override,
                clock,
                gh_version,
                gh_socket,
            )),
            identities: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// Tests: a shorter whole-call deadline.
    #[cfg(test)]
    pub(crate) fn with_call_timeout(mut self, deadline: Duration) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.call_timeout = deadline;
        }
        self
    }

    /// Tests: report this source fingerprint in credential snapshots (the recorder's value).
    #[cfg(test)]
    pub(crate) fn with_source_fingerprint(mut self, fingerprint: &str) -> Self {
        if let Some(shared) = Arc::get_mut(&mut self.shared) {
            shared.source_fingerprint_override = Some(fingerprint.to_owned());
        }
        self
    }

    #[cfg(test)]
    pub(crate) fn with_prober(
        mut self,
        prober: Arc<dyn super::super::v1_wire::statuses::Prober>,
    ) -> Self {
        Arc::get_mut(&mut self.shared)
            .expect("unshared test backend")
            .prober = prober;
        self
    }

    /// Pin the credential to `host` and remember it for the quota report.
    fn context(
        &self,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        host: &str,
        fence: Option<DispatchFence>,
        missing: ForgeError,
    ) -> Result<Ctx, ForgeError> {
        if identity.provider() != "github" || identity.is_gitlab_cli() {
            return Err(ForgeError::Unavailable);
        }
        let value = value.ok_or(missing)?;
        let pinned = bind(identity, value, host)?;
        {
            let mut identities = self
                .identities
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !identities
                .iter()
                .any(|(scope, _, _)| *scope == pinned.fingerprint)
            {
                if identities.len() >= MAX_IDENTITIES {
                    identities.remove(0);
                }
                identities.push((
                    pinned.fingerprint.clone(),
                    pinned.host.clone(),
                    identity.clone(),
                ));
            }
        }
        Ok(Ctx::new(
            self.shared.clone(),
            identity.clone(),
            pinned,
            fence,
        ))
    }

    /// Run one helper method under a pinned credential (tests call this with fixture params).
    pub(crate) async fn call(
        cx: Ctx,
        method: &'static str,
        params: Value,
    ) -> Result<Value, ForgeError> {
        let receipts = cx.receipts();
        let deadline = cx.shared.call_timeout;
        match tokio::time::timeout(
            deadline,
            async move { rpc::call(&cx, method, &params).await },
        )
        .await
        {
            Ok(answer) => answer,
            // The helper never cancels a write it started: a mutating write cut by the deadline
            // may have been applied, so it answers like the helper's result_unknown, with the
            // re-runs GitHub already accepted.
            Err(_) if wire::is_mutation(method) => Err(match receipts.accepted_runs() {
                0 => ForgeError::Transport,
                accepted_runs => ForgeError::PartialRerunUnknown { accepted_runs },
            }),
            Err(_) => Err(ForgeError::Timeout),
        }
    }

    /// Tests: a context for `identity` without a fence.
    #[cfg(test)]
    pub(crate) fn test_context(
        &self,
        identity: &CredentialIdentity,
        value: &SecretValue,
        host: &str,
    ) -> Result<Ctx, ForgeError> {
        self.context(identity, Some(value), host, None, ForgeError::Unavailable)
    }

    fn boxed<T: Send + 'static>(
        future: impl std::future::Future<Output = Result<T, ForgeError>> + Send + 'static,
    ) -> BoxFuture<'static, Result<T, ForgeBackendError>> {
        async move {
            future
                .await
                .map_err(|error| Box::new(error) as ForgeBackendError)
        }
        .boxed()
    }
}

/// The host an operation's credential is pinned to: the request's, or the credential's own origin.
fn credential_host(identity: &CredentialIdentity) -> Result<String, ForgeError> {
    normalize_destination(identity.origin()).ok_or(ForgeError::Transport)
}

#[async_trait]
impl NativeForgeBackend for GitHubBackend {}

impl ScopedForgeBackend for GitHubBackend {
    fn quota_report(&self) -> Vec<QuotaReport> {
        let now = self.shared.now();
        let identities = self
            .identities
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        identities
            .into_iter()
            .filter_map(|(scope, host, identity)| {
                let buckets: Vec<QuotaBucket> = self
                    .shared
                    .policy
                    .quota_buckets(&host, &scope)
                    .into_iter()
                    .map(
                        |(resource, limit, remaining, reset_at_ms, restored)| QuotaBucket {
                            resource,
                            limit,
                            remaining,
                            reset_at_ms,
                            restored,
                        },
                    )
                    .collect();
                let mut pauses = self.shared.policy.pauses(&host, &scope, now);
                pauses.sort();
                let refusals: Vec<Refusal> = self
                    .shared
                    .policy
                    .refusals(&host, &scope)
                    .into_iter()
                    .map(|r| Refusal {
                        sequence: r.sequence,
                        operation: r.operation,
                        status: r.status,
                        resource: r.resource,
                        has_retry_after: r.has_retry_after,
                        has_reset: r.has_reset,
                        kind: r.kind.to_owned(),
                        attempt: r.attempt,
                        until: r.until,
                    })
                    .collect();
                if buckets.is_empty() && pauses.is_empty() && refusals.is_empty() {
                    return None;
                }
                let quota = (!buckets.is_empty()).then_some(QuotaSeen {
                    buckets,
                    observed_at_ms: now,
                });
                Some(QuotaReport {
                    identity,
                    quota,
                    pauses,
                    refusals,
                })
            })
            .collect()
    }

    fn dispatch_repository_parent(
        &self,
        request: &RepositoryRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        if context.operation != ForgeOperation::RepositoryParent {
            return Err(Box::new(ForgeError::Unavailable));
        }
        let params = wire::repository_params(request)?;
        let cx = self.context(
            identity,
            value,
            &request.host,
            Some(fence),
            ForgeError::Unauthenticated,
        )?;
        let request = request.clone();
        Ok(Self::boxed(async move {
            let value = Self::call(cx, "repository.parent", params).await?;
            wire::decode_repository(value, &request)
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
        let method = wire::WRITE_METHODS
            .into_iter()
            .find(|m| *m == method)
            .ok_or(ForgeError::BadRequest)?;
        let params = wire::write_params(request, method, input)?;
        let cx = self.context(
            identity,
            value,
            &request.host,
            Some(fence),
            ForgeError::Unavailable,
        )?;
        Ok(Self::boxed(Self::call(cx, method, params)))
    }

    fn dispatch_quota_spend(
        &self,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<Value> {
        let host = credential_host(identity)?;
        let cx = self.context(identity, value, &host, Some(fence), ForgeError::Unavailable)?;
        Ok(Self::boxed(Self::call(
            cx,
            "quota.spend",
            Value::Object(serde_json::Map::new()),
        )))
    }

    fn dispatch_repo_activity_feed(
        &self,
        request: &RepositoryRef,
        input: &Value,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<Value> {
        let params = wire::repo_activity_feed_params(request, input)?;
        let cx = self.context(
            identity,
            value,
            &request.host,
            Some(fence),
            ForgeError::Unavailable,
        )?;
        Ok(Self::boxed(Self::call(cx, "repo.activity_feed", params)))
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
        if context.operation != params.operation() {
            return Err(Box::new(ForgeError::Unavailable));
        }
        let (method, input) = wire::pr_read_input(request, params)?;
        let cx = self.context(
            identity,
            value,
            &request.host,
            Some(fence),
            ForgeError::Unavailable,
        )?;
        let params = params.clone();
        Ok(Self::boxed(async move {
            let value = Self::call(cx, method, input).await?;
            crate::forge::pr_read_decode::decode_pr_read(&params, value)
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
        let (scope_id, scope_hash) = wire::list_scope(request, context, identity)?;
        let params = wire::list_params(request, &scope_id)?;
        let cx = self.context(
            identity,
            value,
            &request.host,
            Some(fence),
            ForgeError::Unauthenticated,
        )?;
        let request = request.clone();
        Ok(Self::boxed(async move {
            let value = Self::call(cx, "pr.list", params).await?;
            wire::decode_list(value, &request, &scope_id, &scope_hash)
        }))
    }

    fn dispatch_search(
        &self,
        request: &PullRequestSearchRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Dispatched<ForgeRead> {
        if context.operation != ForgeOperation::PullRequestSearch {
            return Err(Box::new(ForgeError::Unavailable));
        }
        let (scope_id, scope_hash) = wire::search_scope(request, context, identity)?;
        let params = wire::search_params(request, &scope_id)?;
        let cx = self.context(
            identity,
            value,
            &request.host,
            Some(fence),
            ForgeError::Unauthenticated,
        )?;
        let request = request.clone();
        Ok(Self::boxed(async move {
            let value = Self::call(cx, "pr.search", params).await?;
            wire::decode_search(value, &request, &scope_id, &scope_hash)
        }))
    }

    fn dispatch(
        &self,
        _request: &PullRequestRef,
        _context: &ExecutionContext,
        _identity: &CredentialIdentity,
        _value: &SecretValue,
    ) -> Dispatched<PullRequestSummary> {
        // Like HelperBackend: summaries go through dispatch_operation.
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
        let operation = context.operation;
        let (method, params) = wire::operation_input(request, operation)?;
        let host = if operation == ForgeOperation::ProviderStatus {
            credential_host(identity)?
        } else {
            request.host.clone()
        };
        let cx = self.context(identity, value, &host, Some(fence), ForgeError::Unavailable)?;
        let request = request.clone();
        Ok(Self::boxed(async move {
            let value = Self::call(cx, method, params).await?;
            wire::decode_operation(operation, value, &request)
        }))
    }
}
