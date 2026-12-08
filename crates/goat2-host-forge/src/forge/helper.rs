//! Forge-local, lazy JSONL helper supervisor.
//!
//! The command and initialization parameters are trusted host configuration, never user-supplied
//! protocol fields. Stderr is discarded; only fixed errors cross this boundary. Unix retires the
//! process group. Windows can terminate only the direct child.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(unix)]
use std::io;

use async_trait::async_trait;
use goat2_contracts::PullRequestSummary;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot, watch},
};

use super::{
    DispatchFence, ExecutionContext, ForgeBackend, ForgeBackendError, ForgeError, ForgeOperation,
    ForgeRead, PullRequestListRef, PullRequestRef, ScopedForgeBackend,
    credentials::{
        CredentialError, CredentialIdentity, CredentialMetadata, CredentialSnapshot,
        CredentialSource,
    },
    protocol::{validate_activity, validate_detail, validate_providers},
};
use crate::secrets::SecretValue;
use futures_util::{FutureExt, future::BoxFuture};

#[path = "helper_pr_reads.rs"]
mod pr_reads;
#[path = "helper_pr_search.rs"]
mod pr_search;
#[path = "helper_repository.rs"]
mod repository;

static NEXT_WIRE_ID: AtomicU64 = AtomicU64::new(1);

const FRAME_MAX: usize = 1_048_576;
const MAX_PENDING: usize = 64;
const MAX_LATE: usize = 64;
const MAX_ID: u64 = 9_007_199_254_740_991;
const QUEUE_CAPACITY: usize = 64;
const QUEUE_BYTES: usize = 64 * 1024 * 1024;
// Only one empty-params shutdown frame can occupy the reserved control capacity.
const SHUTDOWN_BYTES: usize = 128;

/// Trusted launch configuration. Construction performs no I/O.
#[derive(Clone, Debug)]
pub struct HelperConfig {
    /// Absolute path to the real Node (or Electron-as-Node) executable, never a
    /// shim that re-spawns Node. The supervisor relies on its direct child being
    /// the helper for process-group, nice and exit observation, and on the
    /// helper receiving exactly the allowlisted environment.
    pub program: PathBuf,
    /// Arguments identifying the helper entry point.
    pub args: Vec<OsString>,
    /// Initialize params selected by the host, not by a protocol client.
    pub initialize: Value,
    /// Per-call deadline includes waiting for startup, admission, write and response.
    pub timeout: Duration,
    /// Maximum lifetime of a starting generation. `None` uses twice the per-call budget.
    pub initialization_timeout: Option<Duration>,
    /// When `true`, sets `ELECTRON_RUN_AS_NODE=1` on the spawned helper process (for bundled
    /// Electron binaries acting as Node).
    pub run_as_node: bool,
}

/// A single lazily started supervisor shared by all calls to this backend.
pub struct HelperBackend {
    inner: Arc<Inner>,
}

/// Resolves glab's actual identity inside the helper before each cache/flight lookup.
pub struct GitLabCliCredentialSource {
    backend: Arc<HelperBackend>,
    cwd: PathBuf,
    origin: String,
    account: Option<String>,
}

impl GitLabCliCredentialSource {
    pub fn new(
        backend: Arc<HelperBackend>,
        cwd: PathBuf,
        origin: String,
        account: Option<String>,
    ) -> Self {
        Self {
            backend,
            cwd,
            origin,
            account,
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GitLabCliReply {
    provider: String,
    origin: String,
    account: String,
    source_fingerprint: String,
}

#[async_trait]
impl CredentialSource for GitLabCliCredentialSource {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        let cwd = self
            .cwd
            .to_str()
            .filter(|s| !s.is_empty())
            .ok_or(CredentialError::Invalid)?;
        let deadline = tokio::time::Instant::now() + self.backend.inner.config.timeout;
        let result = tokio::time::timeout_at(deadline, async {
            let generation = self.backend.inner.ready(deadline).await?;
            generation
                .call(
                    "credential.gitlab_cli",
                    json!({"cwd": cwd, "origin": self.origin, "account": self.account}),
                    deadline,
                )
                .await
        })
        .await
        .map_err(|_| CredentialError::Unavailable)?
        .map_err(|_| CredentialError::Unavailable)?;
        let reply: GitLabCliReply =
            serde_json::from_value(result).map_err(|_| CredentialError::Unavailable)?;
        if reply.provider != "gitlab"
            || reply.origin != self.origin
            || self.account.as_ref().is_some_and(|a| a != &reply.account)
            || reply.account.is_empty()
            || reply.account.len() > 128
            || !reply.account.bytes().enumerate().all(|(i, b)| {
                b.is_ascii_alphanumeric() || b == b'_' || (i > 0 && (b == b'.' || b == b'-'))
            })
        {
            return Err(CredentialError::Unavailable);
        }
        CredentialSnapshot::gitlab_cli(
            CredentialMetadata {
                provider: reply.provider,
                origin: reply.origin,
                account: Some(reply.account),
                secret_kind: None,
            },
            reply.source_fingerprint,
        )
    }
}

impl HelperBackend {
    /// The account a Forgejo/Gitea token belongs to, read with that token alone through the
    /// helper's Forgejo viewer read (`forge.providers`, `GET /api/v1/user` on `origin`). Only the
    /// Forgejo adapter receives the token; its transport stays on `origin`. Used by
    /// `gitea_credentials` before it makes a snapshot. Any doubt is `Unavailable`.
    pub(crate) async fn forgejo_token_account(
        &self,
        origin: &str,
        token: &SecretValue,
    ) -> Result<String, CredentialError> {
        let host = url::Url::parse(origin)
            .ok()
            .and_then(|url| {
                let name = url.host_str()?.to_ascii_lowercase();
                Some(match url.port() {
                    Some(port) => format!("{name}:{port}"),
                    None => name,
                })
            })
            .ok_or(CredentialError::Invalid)?;
        let params = json!({"credential": {
            "provider": "forgejo",
            "origin": origin,
            "account": null,
            "sourceFingerprint": format!("gitea-verify:{}", uuid::Uuid::new_v4()),
            "value": token.expose(),
        }});
        let deadline = tokio::time::Instant::now() + self.inner.config.timeout;
        let value = tokio::time::timeout_at(deadline, async {
            let generation = self.inner.ready(deadline).await?;
            generation.call("forge.providers", params, deadline).await
        })
        .await
        .map_err(|_| CredentialError::Unavailable)?
        .map_err(|_| CredentialError::Unavailable)?;
        let providers = validate_providers(value).map_err(|_| CredentialError::Unavailable)?;
        let mut forgejo = providers.into_iter().filter(|p| p.kind == "forgejo");
        let (Some(status), None) = (forgejo.next(), forgejo.next()) else {
            return Err(CredentialError::Unavailable);
        };
        match (
            status.auth.status.as_str(),
            status.auth.host,
            status.auth.account,
        ) {
            ("authenticated", Some(reported), Some(account))
                if reported.eq_ignore_ascii_case(&host) && !account.contains(token.expose()) =>
            {
                Ok(account)
            }
            _ => Err(CredentialError::Unavailable),
        }
    }
}

struct Inner {
    config: HelperConfig,
    machine: Mutex<Machine>,
    changed: watch::Sender<u64>,
    pauses: Mutex<HashMap<(CredentialIdentity, PauseMechanism), u64>>,
    /// The helper's last value-free quota report per credential (host diagnostics).
    quota: Mutex<HashMap<CredentialIdentity, QuotaSeen>>,
    refusals: Mutex<HashMap<CredentialIdentity, Vec<Refusal>>>,
}

/// One credential's GitHub buckets as the helper last reported them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaSeen {
    pub buckets: Vec<QuotaBucket>,
    pub observed_at_ms: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaBucket {
    pub resource: String,
    pub limit: u64,
    pub remaining: u64,
    pub reset_at_ms: u64,
    /// Restored from the host after a helper restart, not yet seen on GitHub.
    pub restored: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Refusal {
    pub sequence: u64,
    pub operation: String,
    pub status: u16,
    pub resource: String,
    pub has_retry_after: bool,
    pub has_reset: bool,
    pub kind: String,
    pub attempt: u32,
    pub until: u64,
}
/// One credential's quota and pauses for host diagnostics (no secret, no source fingerprint).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaReport {
    pub identity: CredentialIdentity,
    pub quota: Option<QuotaSeen>,
    /// (mechanism, until in ms since the epoch).
    pub pauses: Vec<(&'static str, u64)>,
    pub refusals: Vec<Refusal>,
}

enum Machine {
    Stopped,
    Starting(Arc<Generation>),
    Ready(Arc<Generation>),
    Stopping(Arc<Generation>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Starting,
    Ready,
    Dead(ForgeError),
}

struct Generation {
    owner: Weak<Inner>,
    pending: Mutex<PendingState>,
    writer: mpsc::Sender<Frame>,
    frame_slots: Arc<Semaphore>,
    frame_bytes: Arc<Semaphore>,
    shutdown_slot: Arc<Semaphore>,
    shutdown_bytes: Arc<Semaphore>,
    status: watch::Sender<Status>,
    stop: watch::Sender<bool>,
    reader_done: watch::Sender<bool>,
    retired: AtomicBool,
    closing: AtomicBool,
    timeout: Duration,
    /// Credentials this helper process already answered with its own pause report (so it applied
    /// the stored pauses sent with every earlier request): it keeps its own state afterwards.
    restored: Mutex<HashSet<CredentialIdentity>>,
    refusal_sequences: Mutex<HashMap<CredentialIdentity, u64>>,
    snapshot_revisions: Mutex<HashMap<CredentialIdentity, u64>>,
}

struct PendingState {
    calls: HashMap<u64, Pending>,
    late: HashMap<u64, Late>,
}
struct Late {
    identity: Option<CredentialIdentity>,
    dispatched: bool,
    expires: tokio::time::Instant,
    kind: LateKind,
}
enum LateKind {
    Request,
    Cancel,
}
struct Pending {
    answer: oneshot::Sender<Result<Value, ForgeError>>,
    dispatched: bool,
    shutdown: bool,
    identity: Option<CredentialIdentity>,
}
struct Frame {
    id: u64,
    bytes: Vec<u8>,
    cancellation: bool,
    fence: Option<DispatchFence>,
    deadline: tokio::time::Instant,
    _slot: OwnedSemaphorePermit,
    _bytes: OwnedSemaphorePermit,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frame")
            .field("id", &self.id)
            .field("bytes", &"<redacted>")
            .field("cancellation", &self.cancellation)
            .finish_non_exhaustive()
    }
}

struct PreparedFrame {
    id: u64,
    bytes: Vec<u8>,
    fence: Option<DispatchFence>,
    identity: Option<CredentialIdentity>,
}
impl std::fmt::Debug for PreparedFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedFrame")
            .field("id", &self.id)
            .field("bytes", &"<redacted>")
            .finish_non_exhaustive()
    }
}
fn next_id() -> Result<u64, ForgeError> {
    NEXT_WIRE_ID
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
            (id <= MAX_ID).then_some(id + 1)
        })
        .map_err(|_| ForgeError::Transport)
}

/// A wire id for a test to use by hand. Tests must never invent literal ids:
/// NEXT_WIRE_ID is shared by every test in the binary, so a literal can equal
/// an id that a call or cancellation in the same generation is handed.
#[cfg(test)]
fn test_wire_id() -> u64 {
    next_id().expect("forge test wire id")
}

type Spawned = (
    Arc<Generation>,
    Child,
    ChildStdin,
    ChildStdout,
    mpsc::Receiver<Frame>,
);

impl HelperBackend {
    /// Create a helper backend; no process is started until the first read.
    pub fn new(config: HelperConfig) -> Self {
        let (changed, _) = watch::channel(0);
        Self {
            inner: Arc::new(Inner {
                config,
                machine: Mutex::new(Machine::Stopped),
                changed,
                pauses: Mutex::new(HashMap::new()),
                quota: Mutex::new(HashMap::new()),
                refusals: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Every credential's last quota report and current pauses (host diagnostics).
    pub fn quota_report(&self) -> Vec<QuotaReport> {
        let now = epoch_ms();
        let pauses = self
            .inner
            .pauses
            .lock()
            .expect("forge pauses poisoned")
            .clone();
        let quota = self
            .inner
            .quota
            .lock()
            .expect("forge quota poisoned")
            .clone();
        let refusals = self
            .inner
            .refusals
            .lock()
            .expect("forge refusals poisoned")
            .clone();
        let mut identities: Vec<CredentialIdentity> = quota.keys().cloned().collect();
        for identity in refusals.keys() {
            if !identities.contains(identity) {
                identities.push(identity.clone());
            }
        }
        for (identity, _) in pauses.keys() {
            if !identities.contains(identity) {
                identities.push(identity.clone());
            }
        }
        identities
            .into_iter()
            .map(|identity| {
                let mut active: Vec<_> = pauses
                    .iter()
                    .filter(|((key, _), until)| *key == identity && **until > now)
                    .map(|((_, mechanism), until)| (mechanism.wire(), *until))
                    .collect();
                active.sort();
                QuotaReport {
                    quota: quota.get(&identity).cloned(),
                    pauses: active,
                    refusals: refusals.get(&identity).cloned().unwrap_or_default(),
                    identity,
                }
            })
            .collect()
    }

    /// Drain and reap within the configured deadline. A timeout is reported while the
    /// background reaper continues retiring the child.
    pub async fn shutdown(&self) -> Result<(), ForgeError> {
        let deadline = tokio::time::Instant::now() + self.inner.config.timeout;
        let generation = {
            let mut machine = self
                .inner
                .machine
                .lock()
                .expect("forge supervisor poisoned");
            let generation = match &*machine {
                Machine::Starting(g) | Machine::Ready(g) | Machine::Stopping(g) => Some(g.clone()),
                Machine::Stopped => None,
            };
            if let Some(generation) = &generation {
                generation.closing.store(true, Ordering::SeqCst);
                *machine = Machine::Stopping(generation.clone());
                self.inner.notify();
            }
            generation
        };
        if let Some(generation) = generation {
            let drain = if generation.retired.load(Ordering::SeqCst) {
                Ok(())
            } else {
                tokio::time::timeout_at(deadline, generation.call("shutdown", json!({}), deadline))
                    .await
                    .map_err(|_| ForgeError::Timeout)
                    .and_then(|result| result.map(|_| ()))
            };
            generation.retire(ForgeError::Transport);
            let mut changed = self.inner.changed.subscribe();
            tokio::time::timeout_at(deadline, async {
                loop {
                    if matches!(
                        *self
                            .inner
                            .machine
                            .lock()
                            .expect("forge supervisor poisoned"),
                        Machine::Stopped
                    ) {
                        break;
                    }
                    if changed.changed().await.is_err() {
                        break;
                    }
                }
            })
            .await
            .map_err(|_| ForgeError::Timeout)?;
            drain?;
        }
        Ok(())
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let machine = self.machine.get_mut().expect("forge supervisor poisoned");
        if let Machine::Starting(g) | Machine::Ready(g) | Machine::Stopping(g) = machine {
            g.retire(ForgeError::Transport);
        }
    }
}

#[async_trait]
impl ForgeBackend for HelperBackend {
    async fn read_pr(
        &self,
        request: &PullRequestRef,
        params: &super::PrReadParams,
    ) -> Result<ForgeRead, ForgeBackendError> {
        pr_reads::read_fake(self, request, params).await
    }
    async fn read_pull_request(
        &self,
        request: &PullRequestRef,
    ) -> Result<PullRequestSummary, ForgeBackendError> {
        let deadline = tokio::time::Instant::now() + self.inner.config.timeout;
        let operation = async {
            let generation = self.inner.ready(deadline).await?;
            let cwd = request
                .cwd
                .to_str()
                .filter(|s| !s.is_empty())
                .ok_or(ForgeError::Transport)?;
            let result = generation
                .call(
                    "pr.get",
                    json!({
                        "cwd": cwd, "host": request.host, "repository": request.repository,
                        "number": request.number.get()
                    }),
                    deadline,
                )
                .await?;
            match validate_summary(result, request) {
                Ok(summary) => Ok(summary),
                Err(error) => {
                    generation.retire(error);
                    Err(error)
                }
            }
        };
        let result = tokio::time::timeout_at(deadline, operation)
            .await
            .unwrap_or(Err(ForgeError::Timeout));
        result.map_err(|e| Box::new(e) as ForgeBackendError)
    }
}

impl ScopedForgeBackend for HelperBackend {
    fn quota_report(&self) -> Vec<QuotaReport> {
        HelperBackend::quota_report(self)
    }
    fn dispatch_pr_read(
        &self,
        request: &PullRequestRef,
        params: &super::PrReadParams,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        pr_reads::dispatch(self, request, params, context, identity, value, fence)
    }
    fn dispatch_repository_parent(
        &self,
        request: &super::RepositoryRef,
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
        request: &super::PullRequestSearchRef,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum PauseMechanism {
    PrimaryQuotaReserve,
    RateLimitBackoff,
    PrimaryCore,
    PrimaryGraphql,
    PrimarySearch,
    PrimaryCodeSearch,
    ReserveCore,
    ReserveGraphql,
    ReserveSearch,
    ReserveCodeSearch,
}
impl PauseMechanism {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "primary-quota-reserve" => Some(Self::PrimaryQuotaReserve),
            "rate-limit-backoff" => Some(Self::RateLimitBackoff),
            "primary-core" => Some(Self::PrimaryCore),
            "primary-graphql" => Some(Self::PrimaryGraphql),
            "primary-search" => Some(Self::PrimarySearch),
            "primary-code_search" => Some(Self::PrimaryCodeSearch),
            "reserve-core" => Some(Self::ReserveCore),
            "reserve-graphql" => Some(Self::ReserveGraphql),
            "reserve-search" => Some(Self::ReserveSearch),
            "reserve-code_search" => Some(Self::ReserveCodeSearch),
            _ => None,
        }
    }
    fn wire(self) -> &'static str {
        match self {
            Self::PrimaryQuotaReserve => "primary-quota-reserve",
            Self::RateLimitBackoff => "rate-limit-backoff",
            Self::PrimaryCore => "primary-core",
            Self::PrimaryGraphql => "primary-graphql",
            Self::PrimarySearch => "primary-search",
            Self::PrimaryCodeSearch => "primary-code_search",
            Self::ReserveCore => "reserve-core",
            Self::ReserveGraphql => "reserve-graphql",
            Self::ReserveSearch => "reserve-search",
            Self::ReserveCodeSearch => "reserve-code_search",
        }
    }
}
fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(MAX_ID as u128) as u64
}
fn wire_identity(identity: &CredentialIdentity) -> Value {
    let mut value = json!({"provider": identity.provider(), "origin": identity.origin(), "account": identity.account(), "sourceFingerprint": identity.source_fingerprint()});
    if let Some((id, generation)) = identity.configured() {
        value["credentialId"] = json!(id.as_str());
        value["generation"] = json!(generation);
    }
    value
}
pub(super) const ALLOWED_ENV_VARS: &[&str] = &[
    "PATH",
    "HOME",
    "TMPDIR",
    "TEMP",
    "TMP",
    "LANG",
    "LC_ALL",
    "SYSTEMROOT",
    "WINDIR",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "HOMEDRIVE",
    "HOMEPATH",
    "PROGRAMDATA",
    "SYSTEMDRIVE",
    "COMSPEC",
    "PATHEXT",
];

impl Inner {
    /// Hands a credential's stored pauses to a helper process with every request until the
    /// process answers one with its own pause report ([receive_frame]): a refused, cancelled or
    /// still running first request cannot lose them, and a concurrent one restores them too.
    fn restore_frame(
        &self,
        generation: &Generation,
        mut frame: PreparedFrame,
    ) -> Result<PreparedFrame, ForgeError> {
        let Some(identity) = &frame.identity else {
            return Ok(frame);
        };
        if generation
            .restored
            .lock()
            .expect("forge restored poisoned")
            .contains(identity)
        {
            return Ok(frame);
        }
        let mut pauses = self.pauses.lock().expect("forge pauses poisoned");
        pauses.retain(|_, until| *until > epoch_ms());
        let updates: Vec<_> = pauses
            .iter()
            .filter(|((key, _), _)| key == identity)
            .map(|((_, mechanism), until)| json!({"mechanism":mechanism.wire(),"until":until}))
            .collect();
        if !updates.is_empty() {
            let mut value: Value =
                serde_json::from_slice(&frame.bytes).map_err(|_| ForgeError::Transport)?;
            value["params"]["pauses"] = json!(updates);
            let mut bytes = serde_json::to_vec(&value).map_err(|_| ForgeError::Transport)?;
            if bytes.len() > FRAME_MAX {
                return Err(ForgeError::Transport);
            }
            bytes.push(b'\n');
            frame.bytes = bytes;
        }
        Ok(frame)
    }
    async fn ready(
        self: &Arc<Self>,
        deadline: tokio::time::Instant,
    ) -> Result<Arc<Generation>, ForgeError> {
        let mut changed = self.changed.subscribe();
        let generation = loop {
            let candidate = {
                let mut machine = self.machine.lock().expect("forge supervisor poisoned");
                match &*machine {
                    Machine::Ready(g) | Machine::Starting(g)
                        if !g.retired.load(Ordering::SeqCst) =>
                    {
                        Some(g.clone())
                    }
                    Machine::Ready(_) | Machine::Starting(_) => None,
                    Machine::Stopping(_) => None,
                    Machine::Stopped => {
                        let (generation, child, stdin, stdout, receiver) = self.spawn()?;
                        *machine = Machine::Starting(generation.clone());
                        // Initialization belongs to the generation, not the read that happened
                        // to start it. By default two request budgets let a caller joining
                        // during the first budget keep its own deadline, while bounding startup.
                        let initialize_deadline = tokio::time::Instant::now()
                            + self
                                .config
                                .initialization_timeout
                                .unwrap_or_else(|| self.config.timeout.saturating_mul(2));
                        launch_tasks(
                            generation.clone(),
                            child,
                            stdin,
                            stdout,
                            receiver,
                            self.config.initialize.clone(),
                            initialize_deadline,
                        );
                        Some(generation)
                    }
                }
            };
            if let Some(generation) = candidate {
                break generation;
            }
            tokio::time::timeout_at(deadline, changed.changed())
                .await
                .map_err(|_| ForgeError::Timeout)?
                .map_err(|_| ForgeError::Transport)?;
        };
        let mut status = generation.status.subscribe();
        loop {
            let current = *status.borrow_and_update();
            match current {
                Status::Ready => return Ok(generation),
                Status::Dead(error) => return Err(error),
                Status::Starting => tokio::time::timeout_at(deadline, status.changed())
                    .await
                    .map_err(|_| ForgeError::Timeout)?
                    .map_err(|_| ForgeError::Transport)?,
            }
        }
    }

    fn spawn(self: &Arc<Self>) -> Result<Spawned, ForgeError> {
        let mut command = Command::new(&self.config.program);
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        command.no_console_window();
        command
            .args(&self.config.args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for key in ALLOWED_ENV_VARS {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        if self.config.run_as_node {
            command.env("ELECTRON_RUN_AS_NODE", "1");
        }
        #[cfg(unix)]
        command.process_group(0);
        // No pre_exec hook: one makes std fork and exec instead of posix_spawn, and on macOS a fork
        // while another host thread is inside a libSystem once-initializer aborts the child before
        // exec (same fix as goat2-engine-acp/src/process.rs). The priority is lowered just below.
        // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
            .map_err(|_| ForgeError::Unavailable)?;
        #[cfg(unix)]
        if let Some(pid) = child.id()
            && lower_helper_priority(pid).is_err()
        {
            // A helper that runs but cannot be lowered is refused, as the old pre-exec hook did.
            // Signal only while waitid still sees our unreaped leader, as signal_then_reap does.
            if child_exited_unreaped(pid).is_ok() {
                // SAFETY: the unreaped child is the leader of this helper's group; dropping it
                // then kills and reaps the leader (kill_on_drop).
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
            }
            return Err(ForgeError::Unavailable);
        }
        let stdin = child.stdin.take().ok_or(ForgeError::Transport)?;
        let stdout = child.stdout.take().ok_or(ForgeError::Transport)?;
        let (writer, receiver) = mpsc::channel(QUEUE_CAPACITY + 1);
        let (status, _) = watch::channel(Status::Starting);
        let (stop, _) = watch::channel(false);
        let (reader_done, _) = watch::channel(false);
        let generation = Arc::new(Generation {
            owner: Arc::downgrade(self),
            pending: Mutex::new(PendingState {
                calls: HashMap::new(),
                late: HashMap::new(),
            }),
            writer,
            frame_slots: Arc::new(Semaphore::new(QUEUE_CAPACITY)),
            frame_bytes: Arc::new(Semaphore::new(QUEUE_BYTES)),
            shutdown_slot: Arc::new(Semaphore::new(1)),
            shutdown_bytes: Arc::new(Semaphore::new(SHUTDOWN_BYTES)),
            status,
            stop,
            reader_done,
            retired: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            timeout: self.config.timeout,
            restored: Mutex::new(HashSet::new()),
            refusal_sequences: Mutex::new(HashMap::new()),
            snapshot_revisions: Mutex::new(HashMap::new()),
        });
        Ok((generation, child, stdin, stdout, receiver))
    }
    fn notify(&self) {
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
    }
}

/// Lowers a just-spawned helper 10 nice levels below the priority it inherited from the spawning
/// thread, capped at 19, from the host right after the spawn. The inherited value is read from the
/// helper itself, so an already-niced calling thread is respected (Linux keeps a nice value per
/// thread). The helper's whole process group is set: on Linux that reaches every thread the helper
/// started before this call, on macOS the value is per process. A helper that already exited has
/// nothing left to lower; `child_task` observes its exit as before.
///
/// Linux edge: setpriority keeps an EACCES from any thread of the group whose nice is already
/// above the target (the host lacks CAP_SYS_NICE), and the helper is then refused; as root the
/// call would raise that thread back to the target. Both need the helper to renice a thread within
/// microseconds of exec, which the Node helper does not do.
#[cfg(unix)]
fn lower_helper_priority(pid: u32) -> io::Result<()> {
    let lower = || {
        // SAFETY: plain syscalls on our own unreaped child and the group it leads. getpriority can
        // legitimately return -1, so errno is cleared first.
        unsafe {
            *errno_location() = 0;
            let inherited = libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t);
            if inherited == -1 && *errno_location() != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::setpriority(libc::PRIO_PGRP, pid as libc::id_t, (inherited + 10).min(19)) != 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    };
    match lower() {
        Err(_) if matches!(child_exited_unreaped(pid), Ok(true)) => Ok(()),
        lowered => lowered,
    }
}

fn launch_tasks(
    generation: Arc<Generation>,
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    receiver: mpsc::Receiver<Frame>,
    initialize: Value,
    deadline: tokio::time::Instant,
) {
    tokio::spawn(writer_task(generation.clone(), stdin, receiver));
    tokio::spawn({
        let generation = generation.clone();
        async move {
            reader_task(generation.clone(), stdout).await;
            generation.reader_done.send_replace(true);
        }
    });
    tokio::spawn(child_task(generation.clone(), child));
    tokio::spawn(late_cleanup(generation.clone()));
    tokio::spawn(initialize_generation(generation, initialize, deadline));
}

async fn initialize_generation(
    generation: Arc<Generation>,
    initialize: Value,
    deadline: tokio::time::Instant,
) {
    let expected_driver = initialize
        .get("driver")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let response = tokio::time::timeout_at(
        deadline,
        generation.call("initialize", initialize, deadline),
    )
    .await;
    let valid = matches!(response, Ok(Ok(ref v)) if v.as_object().is_some_and(|m|
        m.len() == 2 && m.get("protocol") == Some(&json!(1)) && m.get("driver").and_then(Value::as_str) == expected_driver.as_deref()));
    if !valid {
        generation.retire(match response {
            Err(_) => ForgeError::Timeout,
            Ok(Err(e)) => e,
            _ => ForgeError::Transport,
        });
        return;
    }
    if let Some(owner) = generation.owner.upgrade() {
        let mut machine = owner.machine.lock().expect("forge supervisor poisoned");
        if matches!(&*machine, Machine::Starting(g) if Arc::ptr_eq(g, &generation))
            && !generation.retired.load(Ordering::SeqCst)
        {
            *machine = Machine::Ready(generation.clone());
            generation.status.send_replace(Status::Ready);
            owner.notify();
        }
    }
}

impl Generation {
    async fn call(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        deadline: tokio::time::Instant,
    ) -> Result<Value, ForgeError> {
        let id = next_id()?;
        let bytes = encode(id, method, params)?;
        self.call_prepared(
            PreparedFrame {
                id,
                bytes,
                fence: None,
                identity: None,
            },
            method == "shutdown",
            deadline,
        )
        .await
    }

    async fn call_prepared(
        self: &Arc<Self>,
        frame: PreparedFrame,
        shutdown: bool,
        deadline: tokio::time::Instant,
    ) -> Result<Value, ForgeError> {
        let PreparedFrame {
            id,
            bytes,
            fence,
            identity,
        } = frame;
        let rx = {
            let mut pending = self.pending.lock().expect("forge pending poisoned");
            if self.retired.load(Ordering::SeqCst)
                || (!shutdown && self.closing.load(Ordering::SeqCst))
            {
                return Err(ForgeError::Transport);
            }
            if (shutdown && pending.calls.values().any(|call| call.shutdown))
                || (!shutdown
                    && pending.calls.values().filter(|call| !call.shutdown).count() >= MAX_PENDING)
            {
                return Err(ForgeError::Busy);
            }
            if shutdown && bytes.len() > SHUTDOWN_BYTES {
                return Err(ForgeError::Transport);
            }
            let (answer, rx) = oneshot::channel();
            pending.calls.insert(
                id,
                Pending {
                    answer,
                    dispatched: false,
                    shutdown,
                    identity,
                },
            );
            rx
        };
        let mut guard = CallGuard {
            generation: self.clone(),
            id,
            armed: true,
        };
        let (_slot, _bytes) = self.reserve(bytes.len(), shutdown).await?;
        if self
            .writer
            .send(Frame {
                id,
                bytes,
                cancellation: false,
                fence,
                deadline,
                _slot,
                _bytes,
            })
            .await
            .is_err()
        {
            self.retire(ForgeError::Transport);
            return Err(ForgeError::Transport);
        }
        let result = rx.await.unwrap_or(Err(ForgeError::Transport));
        guard.armed = false;
        result
    }

    fn cancel(self: &Arc<Self>, id: u64) {
        let cancel = {
            let mut pending = self.pending.lock().expect("forge pending poisoned");
            let Some(call) = pending.calls.remove(&id) else {
                return;
            };
            if !call.dispatched || self.retired.load(Ordering::SeqCst) {
                return;
            }
            if pending.late.len() + 2 > MAX_LATE {
                drop(pending);
                self.retire(ForgeError::Transport);
                return;
            }
            let Ok(cancel_id) = next_id() else {
                drop(pending);
                self.retire(ForgeError::Transport);
                return;
            };
            let Ok(bytes) = encode(cancel_id, "cancel", json!({"targetId": id})) else {
                drop(pending);
                self.retire(ForgeError::Transport);
                return;
            };
            let expires = tokio::time::Instant::now() + self.timeout;
            pending.late.insert(
                id,
                Late {
                    identity: call.identity,
                    dispatched: true,
                    expires,
                    kind: LateKind::Request,
                },
            );
            pending.late.insert(
                cancel_id,
                Late {
                    identity: None,
                    dispatched: false,
                    expires,
                    kind: LateKind::Cancel,
                },
            );
            (cancel_id, bytes)
        };
        let Some((_slot, _bytes)) = self.try_reserve(cancel.1.len()) else {
            self.retire(ForgeError::Transport);
            return;
        };
        if self
            .writer
            .try_send(Frame {
                id: cancel.0,
                bytes: cancel.1,
                cancellation: true,
                fence: None,
                deadline: tokio::time::Instant::now() + self.timeout,
                _slot,
                _bytes,
            })
            .is_err()
        {
            self.retire(ForgeError::Transport);
        }
    }

    async fn reserve(
        &self,
        bytes: usize,
        shutdown: bool,
    ) -> Result<(OwnedSemaphorePermit, OwnedSemaphorePermit), ForgeError> {
        let (slots, budget) = if shutdown {
            (&self.shutdown_slot, &self.shutdown_bytes)
        } else {
            (&self.frame_slots, &self.frame_bytes)
        };
        let mut stop = self.stop.subscribe();
        if *stop.borrow() {
            return Err(ForgeError::Transport);
        }
        let slot = tokio::select! {
            _ = stop.changed() => return Err(ForgeError::Transport),
            slot = slots.clone().acquire_owned() => slot.map_err(|_| ForgeError::Transport)?,
        };
        if *stop.borrow() {
            return Err(ForgeError::Transport);
        }
        let bytes = tokio::select! {
            _ = stop.changed() => return Err(ForgeError::Transport),
            permit = budget.clone().acquire_many_owned(bytes as u32) => permit.map_err(|_| ForgeError::Transport)?,
        };
        if *stop.borrow() {
            return Err(ForgeError::Transport);
        }
        Ok((slot, bytes))
    }

    fn try_reserve(&self, bytes: usize) -> Option<(OwnedSemaphorePermit, OwnedSemaphorePermit)> {
        let slot = self.frame_slots.clone().try_acquire_owned().ok()?;
        let bytes = self
            .frame_bytes
            .clone()
            .try_acquire_many_owned(bytes as u32)
            .ok()?;
        Some((slot, bytes))
    }

    fn retire(&self, error: ForgeError) {
        if self.retired.swap(true, Ordering::SeqCst) {
            return;
        }
        // Publish Stopping before waking the reaper: a fast child exit must not complete
        // retirement while this generation is still recorded as Ready/Starting.
        if let Some(owner) = self.owner.upgrade() {
            let mut machine = owner.machine.lock().expect("forge supervisor poisoned");
            match &*machine {
                Machine::Starting(g) | Machine::Ready(g) if std::ptr::eq(Arc::as_ptr(g), self) => {
                    *machine = Machine::Stopping(g.clone());
                    owner.notify();
                }
                _ => {}
            }
        }
        let calls = {
            let mut pending = self.pending.lock().expect("forge pending poisoned");
            pending.late.clear();
            std::mem::take(&mut pending.calls)
        };
        for (_, call) in calls {
            let _ = call.answer.send(Err(error));
        }
        self.status.send_replace(Status::Dead(error));
        self.stop.send_replace(true);
    }
}

struct CallGuard {
    generation: Arc<Generation>,
    id: u64,
    armed: bool,
}
impl Drop for CallGuard {
    fn drop(&mut self) {
        if self.armed {
            self.generation.cancel(self.id);
        }
    }
}
fn encode(id: u64, method: &str, params: Value) -> Result<Vec<u8>, ForgeError> {
    let mut bytes = serde_json::to_vec(&json!({"id": id, "method": method, "params": params}))
        .map_err(|_| ForgeError::Transport)?;
    if bytes.len() > FRAME_MAX {
        return Err(ForgeError::Transport);
    }
    bytes.push(b'\n');
    Ok(bytes)
}

async fn writer_task<W: AsyncWrite + Unpin>(
    generation: Arc<Generation>,
    mut stdin: W,
    mut receiver: mpsc::Receiver<Frame>,
) {
    let mut stop = generation.stop.subscribe();
    loop {
        if *stop.borrow() {
            break;
        }
        let frame = tokio::select! {
            _ = stop.changed() => break,
            frame = receiver.recv() => match frame { Some(frame) => frame, None => break },
        };
        if let Some(fence) = &frame.fence {
            // Poll the first OS write while the credential record lock is held. If the pipe is
            // not writable, release it and check the fence again on the next poll. Once a byte
            // is written the operation is in flight and completion is fenced by ForgeService.
            let first = tokio::select! {
                _ = stop.changed() => break,
                result = tokio::time::timeout_at(frame.deadline, std::future::poll_fn(|cx| {
                    match fence.run(|| {
                        let mut pending = generation.pending.lock().expect("forge pending poisoned");
                        let Some(call) = pending.calls.get_mut(&frame.id) else {
                            return std::task::Poll::Ready(Err(ForgeError::Cancelled));
                        };
                        match std::pin::Pin::new(&mut stdin).poll_write(cx, &frame.bytes) {
                            std::task::Poll::Ready(Ok(0)) | std::task::Poll::Ready(Err(_)) => std::task::Poll::Ready(Err(ForgeError::Transport)),
                            std::task::Poll::Ready(Ok(count)) => {
                                call.dispatched = true;
                                std::task::Poll::Ready(Ok(count))
                            }
                            std::task::Poll::Pending => std::task::Poll::Pending,
                        }
                    }) {
                        Ok(result) => result,
                        Err(error) => std::task::Poll::Ready(Err(error)),
                    }
                })) => result.unwrap_or(Err(ForgeError::Timeout)),
            };
            match first {
                Ok(count) => {
                    let rest = tokio::select! {
                        _ = stop.changed() => break,
                        result = tokio::time::timeout_at(frame.deadline, stdin.write_all(&frame.bytes[count..])) => result,
                    };
                    if !matches!(rest, Ok(Ok(()))) {
                        generation.retire(ForgeError::Transport);
                        break;
                    }
                }
                Err(ForgeError::Transport) => {
                    generation.retire(ForgeError::Transport);
                    break;
                }
                Err(error) => {
                    let call = generation
                        .pending
                        .lock()
                        .expect("forge pending poisoned")
                        .calls
                        .remove(&frame.id);
                    if let Some(call) = call {
                        let _ = call.answer.send(Err(error));
                    }
                }
            }
            continue;
        }
        if frame.cancellation {
            let mut pending = generation.pending.lock().expect("forge pending poisoned");
            let Some(late) = pending.late.get_mut(&frame.id) else {
                continue;
            };
            if tokio::time::Instant::now() >= frame.deadline {
                drop(pending);
                generation.retire(ForgeError::Transport);
                break;
            }
            late.dispatched = true;
        } else {
            let mut pending = generation.pending.lock().expect("forge pending poisoned");
            let Some(call) = pending.calls.get_mut(&frame.id) else {
                continue;
            };
            if tokio::time::Instant::now() >= frame.deadline {
                let call = pending.calls.remove(&frame.id).expect("call just found");
                drop(pending);
                let _ = call.answer.send(Err(ForgeError::Timeout));
                continue;
            }
            call.dispatched = true;
        }
        let result = tokio::select! {
            _ = stop.changed() => break,
            result = tokio::time::timeout_at(frame.deadline, stdin.write_all(&frame.bytes)) => result,
        };
        if !matches!(result, Ok(Ok(()))) {
            generation.retire(ForgeError::Transport);
            break;
        }
    }
}

async fn late_cleanup(generation: Arc<Generation>) {
    let mut stop = generation.stop.subscribe();
    let period = generation
        .timeout
        .min(Duration::from_secs(1))
        .max(Duration::from_millis(10));
    loop {
        if *stop.borrow() {
            return;
        }
        tokio::select! {
            _ = stop.changed() => return,
            _ = tokio::time::sleep(period) => {
                let failed = {
                    let mut pending = generation.pending.lock().expect("forge pending poisoned");
                    let now = tokio::time::Instant::now();
                    let failed = pending.late.values().any(|entry| !entry.dispatched && entry.expires <= now);
                    pending.late.retain(|_, entry| entry.expires > now);
                    failed
                };
                if failed { generation.retire(ForgeError::Transport); return; }
            }
        }
    }
}

async fn reader_task<R: AsyncRead + Unpin>(generation: Arc<Generation>, mut stdout: R) {
    let mut frame = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut oversized = false;
    loop {
        let count = match stdout.read(&mut chunk).await {
            Ok(n) => n,
            Err(_) => {
                generation.retire(ForgeError::Transport);
                return;
            }
        };
        if count == 0 {
            if !frame.is_empty() && !receive_drained_frame(&generation, &frame) {
                generation.retire(ForgeError::Transport);
            }
            generation.retire(ForgeError::Transport);
            return;
        }
        for &byte in &chunk[..count] {
            if byte == b'\n' {
                if oversized {
                    oversized = false;
                    frame.clear();
                    continue;
                }
                if frame.last() == Some(&b'\r') {
                    frame.pop();
                }
                if !receive_drained_frame(&generation, &frame) {
                    generation.retire(ForgeError::Transport);
                }
                frame.clear();
            } else if !oversized {
                frame.push(byte);
                if frame.len() > FRAME_MAX {
                    generation.retire(ForgeError::Transport);
                    frame.clear();
                    oversized = true;
                }
            }
        }
    }
}

fn receive_drained_frame(generation: &Generation, bytes: &[u8]) -> bool {
    if generation.retired.load(Ordering::SeqCst)
        && let Ok(value) = serde_json::from_slice::<Value>(bytes)
        && value.is_object()
    {
        return true;
    }
    receive_frame(generation, bytes)
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
unsafe fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__error() }
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
unsafe fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__errno_location() }
}

/// The helper's value-free quota report: at most one entry per GitHub bucket, plain numbers only.
fn parse_quota(value: &Value) -> Option<Vec<QuotaBucket>> {
    let items = value.as_array().filter(|items| items.len() <= 4)?;
    let mut buckets: Vec<QuotaBucket> = Vec::new();
    for item in items {
        let item = item.as_object().filter(|item| item.len() == 5)?;
        let resource = item
            .get("resource")
            .and_then(Value::as_str)
            .filter(|resource| {
                matches!(*resource, "core" | "graphql" | "search" | "code_search")
            })?;
        if buckets.iter().any(|bucket| bucket.resource == resource) {
            return None;
        }
        let number = |key: &str| {
            item.get(key)
                .and_then(Value::as_u64)
                .filter(|n| *n <= MAX_ID)
        };
        buckets.push(QuotaBucket {
            resource: resource.to_owned(),
            limit: number("limit")?,
            remaining: number("remaining")?,
            reset_at_ms: number("resetAtMs")?,
            restored: item.get("restored").and_then(Value::as_bool)?,
        });
    }
    Some(buckets)
}

fn record_refusals(generation: &Generation, identity: &CredentialIdentity, report: &Value) -> bool {
    let Some(items) = report.as_array().filter(|items| items.len() <= 32) else {
        return false;
    };
    let mut parsed = Vec::<Refusal>::new();
    for item in items {
        let Ok(event) = serde_json::from_value::<Refusal>(item.clone()) else {
            return false;
        };
        if event.sequence == 0
            || event.sequence > MAX_ID
            || event.until == 0
            || event.until > MAX_ID
            || event.status > 599
            || event.attempt == 0
            || event.attempt > 64
            || event.operation.is_empty()
            || event.operation.len() > 64
            || !event.operation.bytes().enumerate().all(|(i, c)| {
                c.is_ascii_alphabetic() || (i > 0 && (c.is_ascii_digit() || c == b'_' || c == b'.'))
            })
            || !matches!(
                event.resource.as_str(),
                "core" | "graphql" | "search" | "code_search" | "unknown"
            )
            || !matches!(event.kind.as_str(), "primary" | "secondary")
            || parsed
                .last()
                .is_some_and(|previous| previous.sequence >= event.sequence)
        {
            return false;
        }
        parsed.push(event);
    }
    if !parsed.is_empty() {
        let Some(owner) = generation.owner.upgrade() else {
            return false;
        };
        let mut sequences = generation
            .refusal_sequences
            .lock()
            .expect("forge refusal sequences poisoned");
        if sequences.len() >= 64 && !sequences.contains_key(identity) {
            sequences.clear();
        }
        let last = sequences.get(identity).copied().unwrap_or(0);
        let mut stored = owner.refusals.lock().expect("forge refusals poisoned");
        if stored.len() >= 64 && !stored.contains_key(identity) {
            stored.clear();
        }
        let events = stored.entry(identity.clone()).or_default();
        for event in parsed.iter().filter(|event| event.sequence > last) {
            tracing::warn!(operation = %event.operation, status = event.status, resource = %event.resource, has_retry_after = event.has_retry_after, has_reset = event.has_reset, kind = %event.kind, attempt = event.attempt, until = event.until, "GitHub rate limit refusal");
            events.push(event.clone());
        }
        if events.len() > 32 {
            events.drain(..events.len() - 32);
        }
        if let Some(event) = parsed.last() {
            sequences.insert(identity.clone(), last.max(event.sequence));
        }
    }
    true
}

/// Validate the generation-local revision. Legacy replies are accepted only until this
/// credential has sent a versioned snapshot in the current helper generation.
fn snapshot_order(
    generation: &Generation,
    identity: &CredentialIdentity,
    object: &serde_json::Map<String, Value>,
) -> Option<(bool, Option<u64>)> {
    let revision = match object.get("snapshotRevision") {
        None => None,
        Some(value) => Some(
            value
                .as_u64()
                .filter(|value| *value > 0 && *value <= MAX_ID)?,
        ),
    };
    let revisions = generation
        .snapshot_revisions
        .lock()
        .expect("forge snapshot revisions poisoned");
    let previous = revisions.get(identity).copied();
    Some((
        revision.map_or(previous.is_none(), |value| {
            previous.is_none_or(|last| value > last)
        }),
        revision,
    ))
}
fn commit_snapshot_revision(
    generation: &Generation,
    identity: &CredentialIdentity,
    revision: Option<u64>,
    pending: &PendingState,
) -> bool {
    if let Some(revision) = revision {
        let mut revisions = generation
            .snapshot_revisions
            .lock()
            .expect("forge snapshot revisions poisoned");
        if revisions.len() >= MAX_PENDING + MAX_LATE && !revisions.contains_key(identity) {
            // Retain every credential with an outstanding normal or late reply.
            revisions.retain(|key, _| {
                pending
                    .calls
                    .values()
                    .any(|call| call.identity.as_ref() == Some(key))
                    || pending
                        .late
                        .values()
                        .any(|late| late.identity.as_ref() == Some(key))
            });
        }
        if revisions.len() >= MAX_PENDING + MAX_LATE && !revisions.contains_key(identity) {
            return false;
        }
        revisions.insert(identity.clone(), revision);
    }
    true
}

fn receive_frame(generation: &Generation, bytes: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return false;
    };
    let Some(object) = value.as_object() else {
        return false;
    };
    let extras = usize::from(object.contains_key("pauses"))
        + usize::from(object.contains_key("quota"))
        + usize::from(object.contains_key("refusals"))
        + usize::from(object.contains_key("snapshotRevision"));
    if object.len() != 2 + extras || !object.contains_key("id") {
        return false;
    }
    let Some(id) = object
        .get("id")
        .and_then(Value::as_u64)
        .filter(|id| *id > 0 && *id <= MAX_ID)
    else {
        return false;
    };
    let result = if let Some(result) = object.get("result") {
        Ok(result.clone())
    } else if let Some(error) = object.get("error").and_then(Value::as_object) {
        let code = error.get("code").and_then(Value::as_str);
        if error.get("message").and_then(Value::as_str).is_none()
            || !(error.len() == 2
                || (error.len() == 3
                    && code == Some("rate_limited")
                    && error.contains_key("retryAt"))
                || (error.len() == 3
                    && code == Some("result_unknown")
                    && error.contains_key("acceptedRuns")))
        {
            return false;
        }
        let retry_at = match error.get("retryAt") {
            None => None,
            Some(value) => match value
                .as_u64()
                .filter(|value| *value > 0 && *value <= MAX_ID)
            {
                Some(value) => Some(value),
                None => return false,
            },
        };
        let accepted_runs = match error.get("acceptedRuns") {
            None => None,
            Some(value) => match value.as_u64().filter(|value| *value <= 50) {
                Some(value) => Some(value as u8),
                None => return false,
            },
        };
        match code {
            Some("unavailable") => Err(ForgeError::Unavailable),
            Some("not_found") => Err(ForgeError::NotFound),
            Some("cancelled") => Err(ForgeError::Cancelled),
            Some("busy") => Err(ForgeError::Busy),
            Some("rate_limited") => Err(ForgeError::RateLimited { retry_at }),
            Some("unauthenticated") => Err(ForgeError::Unauthenticated),
            Some("forbidden") => Err(ForgeError::Forbidden),
            Some("write_precondition") => Err(ForgeError::WritePrecondition),
            Some("payload_too_large") => Err(ForgeError::PayloadTooLarge),
            Some("origin_viewer_unavailable") => Err(ForgeError::OriginViewerUnavailable),
            Some("checkout_unsupported") => Err(ForgeError::CheckoutUnsupported),
            Some("result_unknown") => Err(match accepted_runs {
                Some(accepted_runs) => ForgeError::PartialRerunUnknown { accepted_runs },
                None => ForgeError::Transport,
            }),
            Some("transport" | "bad_request") => Err(ForgeError::Transport),
            _ => return false,
        }
    } else {
        return false;
    };
    let answer = {
        let mut pending = generation.pending.lock().expect("forge pending poisoned");
        if let Some(call) = pending.calls.get(&id) {
            if !call.dispatched {
                return false;
            }
            let identity = call.identity.as_ref();
            let has_snapshot = object.contains_key("pauses")
                || object.contains_key("quota")
                || object.contains_key("snapshotRevision");
            let (apply_snapshot, revision) = if has_snapshot {
                let Some(identity) = identity else {
                    return false;
                };
                let Some(order) = snapshot_order(generation, identity, object) else {
                    return false;
                };
                order
            } else {
                (false, None)
            };
            if let Some(updates) = object.get("pauses") {
                let Some(identity) = call.identity.as_ref() else {
                    return false;
                };
                let Some(updates) = updates.as_array().filter(|items| items.len() <= 10) else {
                    return false;
                };
                let mut parsed = Vec::new();
                for update in updates {
                    let Some(update) = update.as_object().filter(|item| item.len() == 3) else {
                        return false;
                    };
                    if update.get("identity") != Some(&wire_identity(identity)) {
                        return false;
                    }
                    let Some(mechanism) = update
                        .get("mechanism")
                        .and_then(Value::as_str)
                        .and_then(PauseMechanism::parse)
                    else {
                        return false;
                    };
                    let Some(until) = update
                        .get("until")
                        .and_then(Value::as_u64)
                        .filter(|value| *value > 0 && *value <= MAX_ID)
                    else {
                        return false;
                    };
                    if parsed.iter().any(|(previous, _)| *previous == mechanism) {
                        return false;
                    }
                    parsed.push((mechanism, until));
                }
                if apply_snapshot {
                    let Some(owner) = generation.owner.upgrade() else {
                        return false;
                    };
                    let mut pauses = owner.pauses.lock().expect("forge pauses poisoned");
                    pauses.retain(|_, until| *until > epoch_ms());
                    if generation.retired.load(Ordering::SeqCst) {
                        return false;
                    }
                    let additional = parsed
                        .iter()
                        .filter(|(mechanism, until)| {
                            *until > epoch_ms()
                                && !pauses.contains_key(&(identity.clone(), *mechanism))
                        })
                        .count();
                    if pauses.len() + additional > 64 {
                        return false;
                    }
                    // The helper reports its whole current state for this credential: a pause it no
                    // longer reports was lifted (GitHub showed quota again). Requests sent before this
                    // answer carried the stored pauses, so the helper already applied them.
                    generation
                        .restored
                        .lock()
                        .expect("forge restored poisoned")
                        .insert(identity.clone());
                    pauses.retain(|(key, _), _| key != identity);
                    for (mechanism, until) in parsed {
                        if until > epoch_ms() {
                            pauses.insert((identity.clone(), mechanism), until);
                        }
                    }
                }
            }
            if let Some(report) = object.get("refusals") {
                let Some(identity) = call.identity.as_ref() else {
                    return false;
                };
                if !record_refusals(generation, identity, report) {
                    return false;
                }
            }
            if let Some(report) = object.get("quota") {
                let Some(identity) = call.identity.as_ref() else {
                    return false;
                };
                let Some(buckets) = parse_quota(report) else {
                    return false;
                };
                if apply_snapshot {
                    let Some(owner) = generation.owner.upgrade() else {
                        return false;
                    };
                    let mut quota = owner.quota.lock().expect("forge quota poisoned");
                    if quota.len() >= 64 && !quota.contains_key(identity) {
                        quota.clear();
                    }
                    quota.insert(
                        identity.clone(),
                        QuotaSeen {
                            buckets,
                            observed_at_ms: epoch_ms(),
                        },
                    );
                }
            }
            if apply_snapshot
                && has_snapshot
                && let Some(identity) = identity
                && !commit_snapshot_revision(generation, identity, revision, &pending)
            {
                return false;
            }
            Some(pending.calls.remove(&id).expect("pending call").answer)
        } else if let Some(late) = pending.late.remove(&id) {
            // Keep newly observed refusals from a canceled call. A repeated old report must not
            // resurrect a pause that a newer response has already cleared.
            if !late.dispatched {
                return false;
            }
            let has_snapshot = object.contains_key("pauses")
                || object.contains_key("quota")
                || object.contains_key("snapshotRevision");
            let (apply_snapshot, revision) = if has_snapshot {
                let Some(identity) = late.identity.as_ref() else {
                    return false;
                };
                let Some(order) = snapshot_order(generation, identity, object) else {
                    return false;
                };
                order
            } else {
                (false, None)
            };
            let mut fresh_refusal = false;
            if let Some(report) = object.get("refusals") {
                let Some(identity) = late.identity.as_ref() else {
                    return false;
                };
                let last = generation
                    .refusal_sequences
                    .lock()
                    .expect("forge refusal sequences poisoned")
                    .get(identity)
                    .copied()
                    .unwrap_or(0);
                fresh_refusal = report
                    .as_array()
                    .and_then(|items| items.last())
                    .and_then(|item| item.get("sequence"))
                    .and_then(Value::as_u64)
                    .is_some_and(|sequence| sequence > last);
                if !record_refusals(generation, identity, report) {
                    return false;
                }
            }
            if let Some(updates) = object.get("pauses") {
                let Some(identity) = late.identity.as_ref() else {
                    return false;
                };
                let Some(updates) = updates.as_array().filter(|items| items.len() <= 10) else {
                    return false;
                };
                let mut parsed = Vec::new();
                for update in updates {
                    let Some(update) = update.as_object().filter(|item| item.len() == 3) else {
                        return false;
                    };
                    if update.get("identity") != Some(&wire_identity(identity)) {
                        return false;
                    }
                    let Some(mechanism) = update
                        .get("mechanism")
                        .and_then(Value::as_str)
                        .and_then(PauseMechanism::parse)
                    else {
                        return false;
                    };
                    let Some(until) = update
                        .get("until")
                        .and_then(Value::as_u64)
                        .filter(|value| *value > 0 && *value <= MAX_ID)
                    else {
                        return false;
                    };
                    if parsed.iter().any(|(previous, _)| *previous == mechanism) {
                        return false;
                    }
                    parsed.push((mechanism, until));
                }
                if apply_snapshot && (revision.is_some() || fresh_refusal) {
                    let Some(owner) = generation.owner.upgrade() else {
                        return false;
                    };
                    let mut pauses = owner.pauses.lock().expect("forge pauses poisoned");
                    pauses.retain(|_, until| *until > epoch_ms());
                    if generation.retired.load(Ordering::SeqCst) {
                        return false;
                    }
                    let additional = parsed
                        .iter()
                        .filter(|(mechanism, until)| {
                            *until > epoch_ms()
                                && !pauses.contains_key(&(identity.clone(), *mechanism))
                        })
                        .count();
                    if pauses.len() + additional > 64 {
                        return false;
                    }
                    if revision.is_some() {
                        generation
                            .restored
                            .lock()
                            .expect("forge restored poisoned")
                            .insert(identity.clone());
                        pauses.retain(|(key, _), _| key != identity);
                    }
                    for (mechanism, until) in parsed {
                        if until > epoch_ms() {
                            let entry = pauses.entry((identity.clone(), mechanism)).or_default();
                            *entry = (*entry).max(until);
                        }
                    }
                }
            }
            if let Some(report) = object.get("quota") {
                let Some(identity) = late.identity.as_ref() else {
                    return false;
                };
                let Some(buckets) = parse_quota(report) else {
                    return false;
                };
                if apply_snapshot {
                    let Some(owner) = generation.owner.upgrade() else {
                        return false;
                    };
                    let mut quota = owner.quota.lock().expect("forge quota poisoned");
                    if quota.len() >= 64 && !quota.contains_key(identity) {
                        quota.clear();
                    }
                    quota.insert(
                        identity.clone(),
                        QuotaSeen {
                            buckets,
                            observed_at_ms: epoch_ms(),
                        },
                    );
                }
            }
            if apply_snapshot
                && has_snapshot
                && let Some(identity) = late.identity.as_ref()
                && !commit_snapshot_revision(generation, identity, revision, &pending)
            {
                return false;
            }
            if matches!(late.kind, LateKind::Cancel)
                && !matches!(&result, Ok(value) if value.as_object().is_some_and(|object| object.is_empty()))
            {
                return false;
            }
            None
        } else {
            return false;
        }
    };
    if let Some(answer) = answer {
        let _ = answer.send(result);
    }
    true
}

// Observe exit without reaping: a zombie still pins the helper's group ID until
// the group has been signalled. Never poll Child::wait before that signal.
#[cfg(unix)]
fn child_exited_unreaped(pid: u32) -> io::Result<bool> {
    // SAFETY: zero is a valid initial value for siginfo_t; waitid fills it for our child.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: the PID is our child and info points to valid writable storage.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == 0 {
            break;
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    // SAFETY: waitid initialized info, and a zero si_pid means no waitable exit.
    Ok(unsafe { info.si_pid() } != 0)
}

#[cfg(unix)]
async fn signal_then_reap<F>(child: &mut Child, pid: u32, signal: F)
where
    F: FnOnce(u32),
{
    // If ownership has unexpectedly been lost, do not signal a possibly reused ID.
    if child_exited_unreaped(pid).is_ok() {
        signal(pid);
    }
    let _ = child.wait().await;
}

async fn child_task(generation: Arc<Generation>, mut child: Child) {
    let pid = child.id();
    let mut stop = generation.stop.subscribe();
    #[cfg(unix)]
    if let Some(pid) = pid {
        while !*stop.borrow() {
            match child_exited_unreaped(pid) {
                Ok(true) | Err(_) => {
                    generation.retire(ForgeError::Transport);
                    break;
                }
                Ok(false) => {}
            }
            tokio::select! {
                _ = stop.changed() => {},
                _ = tokio::time::sleep(Duration::from_millis(20)) => {},
            }
        }
    }
    #[cfg(not(unix))]
    if !*stop.borrow() {
        tokio::select! {
            _ = stop.changed() => {},
            _ = child.wait() => { generation.retire(ForgeError::Transport); },
        }
    }
    // Another task may have begun retirement while the direct child exited. Wait until that
    // task has published Stopping and settled its pending calls before making it Stopped.
    let mut status = generation.status.subscribe();
    loop {
        if matches!(*status.borrow_and_update(), Status::Dead(_)) {
            break;
        }
        if status.changed().await.is_err() {
            return;
        }
    }
    // Signal while the unreaped leader still pins the numeric process group ID.
    #[cfg(unix)]
    if let Some(pid) = pid {
        signal_then_reap(&mut child, pid, |pid| {
            // SAFETY: the unreaped child is the leader of this helper's group.
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        })
        .await;
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
    let mut reader_done = generation.reader_done.subscribe();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while !*reader_done.borrow_and_update() {
            if reader_done.changed().await.is_err() {
                break;
            }
        }
    })
    .await;
    if let Some(owner) = generation.owner.upgrade() {
        let mut machine = owner.machine.lock().expect("forge supervisor poisoned");
        if matches!(&*machine, Machine::Stopping(g) if Arc::ptr_eq(g, &generation)) {
            *machine = Machine::Stopped;
            owner.notify();
        }
    }
}

pub(super) fn validate_summary(
    value: Value,
    request: &PullRequestRef,
) -> Result<PullRequestSummary, ForgeError> {
    let object = value.as_object().ok_or(ForgeError::Transport)?;
    const FIELDS: &[&str] = &[
        "host",
        "repository",
        "number",
        "url",
        "state",
        "title",
        "headBranch",
        "baseBranch",
        "isDraft",
        "updatedAt",
        "syncedAt",
        "author",
        "additions",
        "deletions",
        "changedFiles",
        "reviewDecision",
        "checksState",
        "mergeability",
        "rebaseRequired",
        "labels",
        "viewerReviewRequested",
        "mergedAt",
        "closedAt",
    ];
    if object.keys().any(|key| !FIELDS.contains(&key.as_str())) {
        return Err(ForgeError::Transport);
    }
    if let Some(labels) = object.get("labels") {
        let valid = labels.as_array().is_some_and(|items| {
            items.len() <= 20
                && items.iter().all(|item| {
                    item.as_object().is_some_and(|label| {
                        label.len() == 2
                            && label
                                .get("name")
                                .and_then(Value::as_str)
                                .is_some_and(|name| {
                                    !name.is_empty()
                                        && name == name.trim()
                                        && name.len() <= 512
                                        && !name.chars().any(char::is_control)
                                })
                            && label.get("color").is_some_and(|color| {
                                color.is_null()
                                    || color.as_str().is_some_and(|color| {
                                        color.len() == 6
                                            && color.bytes().all(|b| b.is_ascii_hexdigit())
                                    })
                            })
                    })
                })
        });
        if !valid {
            return Err(ForgeError::Transport);
        }
    }
    for key in [
        "host",
        "repository",
        "url",
        "state",
        "title",
        "headBranch",
        "baseBranch",
        "syncedAt",
    ] {
        if !object.get(key).is_some_and(Value::is_string) {
            return Err(ForgeError::Transport);
        }
    }
    if !["host", "repository"].iter().all(|key| {
        object
            .get(*key)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    }) || !object.get("isDraft").is_some_and(Value::is_boolean)
        || !object
            .get("updatedAt")
            .is_some_and(|v| v.is_null() || v.is_string())
        || object
            .get("number")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0 && *n <= u32::MAX as u64)
            .is_none()
    {
        return Err(ForgeError::Transport);
    }
    for key in ["additions", "deletions", "changedFiles"] {
        if object
            .get(key)
            .is_some_and(|v| v.as_u64().is_none_or(|n| n > u32::MAX as u64))
        {
            return Err(ForgeError::Transport);
        }
    }
    for key in ["reviewDecision", "checksState", "mergeability"] {
        if object.get(key).is_some_and(|v| !v.is_string()) {
            return Err(ForgeError::Transport);
        }
    }
    if object
        .get("rebaseRequired")
        .is_some_and(|v| !v.is_boolean())
    {
        return Err(ForgeError::Transport);
    }
    if object
        .get("viewerReviewRequested")
        .is_some_and(|v| !v.is_boolean())
    {
        return Err(ForgeError::Transport);
    }
    for key in ["mergedAt", "closedAt"] {
        if object
            .get(key)
            .is_some_and(|v| v.as_str().is_none_or(|s| s.trim().is_empty()))
        {
            return Err(ForgeError::Transport);
        }
    }
    if let Some(author) = object.get("author") {
        let author = author.as_object().ok_or(ForgeError::Transport)?;
        if author
            .keys()
            .any(|key| !["login", "name", "avatarUrl", "isBot"].contains(&key.as_str()))
            || !author.get("login").is_some_and(Value::is_string)
            || !["name", "avatarUrl"].iter().all(|key| {
                author
                    .get(*key)
                    .is_some_and(|v| v.is_null() || v.is_string())
            })
            || author.get("isBot").is_some_and(|v| !v.is_boolean())
        {
            return Err(ForgeError::Transport);
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::poll;

    #[tokio::test]
    async fn partial_rerun_error_preserves_only_a_bounded_count() {
        for count in [0, 2, 50] {
            let (generation, _) = generation();
            let id = test_wire_id();
            let (answer, result) = oneshot::channel();
            generation.pending.lock().unwrap().calls.insert(
                id,
                Pending {
                    answer,
                    dispatched: true,
                    shutdown: false,
                    identity: None,
                },
            );
            let frame = serde_json::to_vec(&json!({"id":id,"error":{"code":"result_unknown","message":"ignored","acceptedRuns":count}})).unwrap();
            assert!(receive_frame(&generation, &frame));
            assert_eq!(
                result.await.unwrap(),
                Err(ForgeError::PartialRerunUnknown {
                    accepted_runs: count as u8
                })
            );
        }
        for count in [json!(51), json!(-1), json!("2")] {
            let (generation, _) = generation();
            let id = test_wire_id();
            let (answer, _result) = oneshot::channel();
            generation.pending.lock().unwrap().calls.insert(
                id,
                Pending {
                    answer,
                    dispatched: true,
                    shutdown: false,
                    identity: None,
                },
            );
            let frame = serde_json::to_vec(&json!({"id":id,"error":{"code":"result_unknown","message":"ignored","acceptedRuns":count}})).unwrap();
            assert!(!receive_frame(&generation, &frame));
        }
    }

    #[test]
    fn summary_labels_are_bounded_and_validated() {
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "github.com".into(),
            repository: "acme/repo".into(),
            number: std::num::NonZeroU32::new(7).unwrap(),
        };
        let mut value = json!({"host":"github.com","repository":"acme/repo","number":7,"url":"https://github.com/acme/repo/pull/7","state":"open","title":"PR","headBranch":"topic","baseBranch":"main","isDraft":false,"updatedAt":null,"syncedAt":"2026-01-01T00:00:00Z","labels":[{"name":"bug","color":"ff0000"}]});
        assert_eq!(
            validate_summary(value.clone(), &request)
                .unwrap()
                .labels
                .unwrap()[0]
                .name,
            "bug"
        );
        value["labels"] = json!([{ "name": "release", "color": null }]);
        assert!(validate_summary(value.clone(), &request).is_ok());
        value["labels"] = json!([{ "name": "bug", "color": "bad" }]);
        assert!(validate_summary(value.clone(), &request).is_err());
        value["labels"] = json!(vec![json!({"name":"bug","color":"ff0000"}); 21]);
        assert!(validate_summary(value, &request).is_err());
    }

    fn generation() -> (Arc<Generation>, mpsc::Receiver<Frame>) {
        let (writer, receiver) = mpsc::channel(QUEUE_CAPACITY + 1);
        let (status, _) = watch::channel(Status::Starting);
        let (stop, _) = watch::channel(false);
        (
            Arc::new(Generation {
                owner: Weak::new(),
                pending: Mutex::new(PendingState {
                    calls: HashMap::new(),
                    late: HashMap::new(),
                }),
                writer,
                frame_slots: Arc::new(Semaphore::new(QUEUE_CAPACITY)),
                frame_bytes: Arc::new(Semaphore::new(QUEUE_BYTES)),
                shutdown_slot: Arc::new(Semaphore::new(1)),
                shutdown_bytes: Arc::new(Semaphore::new(SHUTDOWN_BYTES)),
                status,
                stop,
                reader_done: watch::channel(false).0,
                retired: AtomicBool::new(false),
                closing: AtomicBool::new(false),
                timeout: Duration::from_secs(5),
                restored: Mutex::new(HashSet::new()),
                refusal_sequences: Mutex::new(HashMap::new()),
                snapshot_revisions: Mutex::new(HashMap::new()),
            }),
            receiver,
        )
    }

    #[test]
    fn obsolete_process_group_frames_are_rejected() {
        let (generation, _) = generation();
        assert!(!receive_frame(
            &generation,
            br#"{"processGroup":{"state":"start","pgid":42}}"#
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn helper_group_is_signalled_while_exited_leader_is_unreaped() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "printf ready; read line"])
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let mut ready = [0; 5];
        tokio::time::timeout(Duration::from_secs(10), stdout.read_exact(&mut ready))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&ready, b"ready");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"exit\n")
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while !child_exited_unreaped(pid).unwrap() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let mut signalled = false;
        signal_then_reap(&mut child, pid, |id| {
            assert_eq!(id, pid);
            assert!(
                child_exited_unreaped(id).unwrap(),
                "leader must remain unreaped at signal"
            );
            signalled = true;
        })
        .await;
        assert!(signalled);
        assert_eq!(
            child_exited_unreaped(pid).unwrap_err().raw_os_error(),
            Some(libc::ECHILD)
        );
    }

    #[tokio::test]
    async fn helper_pending_limit_and_pre_dispatch_drop_are_bounded() {
        let (generation, mut receiver) = generation();
        let mut calls: Vec<_> = (0..MAX_PENDING)
            .map(|_| {
                Box::pin(generation.call(
                    "pr.get",
                    json!({}),
                    tokio::time::Instant::now() + generation.timeout,
                ))
            })
            .collect();
        for call in &mut calls {
            assert!(poll!(call.as_mut()).is_pending());
        }
        tokio::time::timeout(Duration::from_secs(1), async {
            while receiver.len() < MAX_PENDING {
                for call in &mut calls {
                    assert!(poll!(call.as_mut()).is_pending());
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            generation
                .call(
                    "pr.get",
                    json!({}),
                    tokio::time::Instant::now() + generation.timeout
                )
                .await,
            Err(ForgeError::Busy)
        );
        assert_eq!(generation.pending.lock().unwrap().calls.len(), MAX_PENDING);
        drop(calls);
        assert!(generation.pending.lock().unwrap().calls.is_empty());
        assert!(generation.pending.lock().unwrap().late.is_empty());
        let mut queued = 0;
        while receiver.try_recv().is_ok() {
            queued += 1;
        }
        assert_eq!(queued, MAX_PENDING);
    }

    #[tokio::test]
    async fn shutdown_has_reserved_pending_frame_and_byte_capacity() {
        let (generation, mut receiver) = generation();
        let deadline = tokio::time::Instant::now() + generation.timeout;
        let mut reads: Vec<_> = (0..MAX_PENDING)
            .map(|_| Box::pin(generation.call("pr.get", json!({}), deadline)))
            .collect();
        for read in &mut reads {
            assert!(poll!(read.as_mut()).is_pending());
        }
        tokio::time::timeout(Duration::from_secs(1), async {
            while receiver.len() < QUEUE_CAPACITY {
                for read in &mut reads {
                    assert!(poll!(read.as_mut()).is_pending());
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(receiver.len(), QUEUE_CAPACITY);
        let remaining = generation.frame_bytes.available_permits();
        let _ordinary_bytes = generation
            .frame_bytes
            .clone()
            .try_acquire_many_owned(remaining as u32)
            .unwrap();
        assert_eq!(generation.frame_bytes.available_permits(), 0);
        assert_eq!(generation.frame_slots.available_permits(), 0);

        let mut shutdown = Box::pin(generation.call("shutdown", json!({}), deadline));
        tokio::time::timeout(Duration::from_secs(1), async {
            while receiver.len() < QUEUE_CAPACITY + 1 {
                assert!(poll!(shutdown.as_mut()).is_pending());
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            generation.pending.lock().unwrap().calls.len(),
            MAX_PENDING + 1
        );
        assert_eq!(receiver.len(), QUEUE_CAPACITY + 1);
        assert_eq!(generation.shutdown_slot.available_permits(), 0);
        assert!(generation.shutdown_bytes.available_permits() < SHUTDOWN_BYTES);
        assert_eq!(
            generation.call("shutdown", json!({}), deadline).await,
            Err(ForgeError::Busy)
        );
        assert_eq!(
            generation.call("pr.get", json!({}), deadline).await,
            Err(ForgeError::Busy)
        );

        for _ in 0..QUEUE_CAPACITY {
            assert_eq!(
                serde_json::from_slice::<Value>(&receiver.recv().await.unwrap().bytes).unwrap()["method"],
                "pr.get"
            );
        }
        let frame = receiver.recv().await.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&frame.bytes).unwrap()["method"],
            "shutdown"
        );
        drop(shutdown);
        drop(reads);
        assert!(generation.pending.lock().unwrap().calls.is_empty());
    }

    #[tokio::test]
    async fn shutdown_drains_sixty_four_held_reads_in_order() {
        use tokio::io::{AsyncBufReadExt, BufReader};

        let backend = Arc::new(HelperBackend::new(HelperConfig {
            program: "unused".into(),
            args: vec![],
            initialize: json!({}),
            timeout: Duration::from_secs(5),
            initialization_timeout: None,
            run_as_node: false,
        }));
        let (mut generation, receiver) = generation();
        Arc::get_mut(&mut generation).unwrap().owner = Arc::downgrade(&backend.inner);
        generation.status.send_replace(Status::Ready);
        *backend.inner.machine.lock().unwrap() = Machine::Ready(generation.clone());
        let (writer, peer) = tokio::io::duplex(16_384);
        let mut peer = BufReader::new(peer);
        let (reader, mut replies) = tokio::io::duplex(16_384);
        let writer_task = tokio::spawn(writer_task(generation.clone(), writer, receiver));
        let reader_task = tokio::spawn(reader_task(generation.clone(), reader));
        // Stand in for child_task's reaper; the wire and supervisor tasks are real.
        let reaper = tokio::spawn({
            let owner = backend.inner.clone();
            let generation = generation.clone();
            async move {
                let mut stop = generation.stop.subscribe();
                while !*stop.borrow_and_update() {
                    stop.changed().await.unwrap();
                }
                let mut machine = owner.machine.lock().unwrap();
                assert!(matches!(&*machine, Machine::Stopping(g) if Arc::ptr_eq(g, &generation)));
                *machine = Machine::Stopped;
                owner.notify();
            }
        });

        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut reads: Vec<_> = (0..MAX_PENDING)
            .map(|_| Box::pin(generation.call("pr.get", json!({}), deadline)))
            .collect();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                for read in &mut reads {
                    assert!(poll!(read.as_mut()).is_pending());
                }
                let all_dispatched = {
                    let pending = generation.pending.lock().unwrap();
                    pending.calls.len() == MAX_PENDING
                        && pending.calls.values().all(|call| call.dispatched)
                };
                if all_dispatched {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("all held reads must reach the writer");

        let mut ids = Vec::new();
        for _ in 0..MAX_PENDING {
            let mut line = String::new();
            peer.read_line(&mut line).await.unwrap();
            let frame: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(frame["method"], "pr.get");
            ids.push(frame["id"].as_u64().unwrap());
        }
        let shutdown = tokio::spawn({
            let backend = backend.clone();
            async move { backend.shutdown().await }
        });
        let mut line = String::new();
        let count = tokio::time::timeout(Duration::from_secs(2), peer.read_line(&mut line))
            .await
            .expect("shutdown must reach the writer with 64 reads held")
            .unwrap();
        assert!(count > 0, "writer closed before shutdown was sent");
        let frame: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(frame["method"], "shutdown");
        let shutdown_id = frame["id"].as_u64().unwrap();

        let mut wire = Vec::new();
        for id in ids {
            serde_json::to_writer(&mut wire, &json!({"id":id,"result":{"ok":true}})).unwrap();
            wire.push(b'\n');
        }
        serde_json::to_writer(&mut wire, &json!({"id":shutdown_id,"result":{}})).unwrap();
        wire.push(b'\n');
        replies.write_all(&wire).await.unwrap();
        for result in futures_util::future::join_all(reads).await {
            assert_eq!(result, Ok(json!({"ok":true})));
        }
        assert_eq!(shutdown.await.unwrap(), Ok(()));
        reaper.await.unwrap();
        writer_task.await.unwrap();
        drop(replies);
        reader_task.await.unwrap();
    }

    #[test]
    fn writer_budget_counts_frame_delimiters_and_active_writes() {
        let (generation, _receiver) = generation();
        let permits: Vec<_> = (0..63)
            .map(|_| generation.try_reserve(FRAME_MAX + 1).unwrap())
            .collect();
        assert!(generation.try_reserve(FRAME_MAX + 1).is_none());
        assert_eq!(generation.frame_slots.available_permits(), 1);
        assert_eq!(generation.frame_bytes.available_permits(), FRAME_MAX - 63);
        drop(permits);
        assert_eq!(generation.frame_slots.available_permits(), QUEUE_CAPACITY);
        assert_eq!(generation.frame_bytes.available_permits(), QUEUE_BYTES);
    }

    #[tokio::test]
    async fn dispatched_cancellation_has_distinct_ids_and_late_replies_settle_once() {
        let (generation, mut receiver) = generation();
        let mut call = Box::pin(generation.call(
            "pr.get",
            json!({}),
            tokio::time::Instant::now() + generation.timeout,
        ));
        assert!(poll!(call.as_mut()).is_pending());
        let frame = receiver.recv().await.unwrap();
        generation
            .pending
            .lock()
            .unwrap()
            .calls
            .get_mut(&frame.id)
            .unwrap()
            .dispatched = true;
        drop(call);
        let cancel = receiver.recv().await.unwrap();
        assert_ne!(cancel.id, frame.id);
        let wire: Value = serde_json::from_slice(&cancel.bytes).unwrap();
        assert_eq!(wire["params"]["targetId"], frame.id);
        // A reply for an undispatched cancellation is a protocol violation.
        let unsolicited = serde_json::to_vec(&json!({"id":cancel.id,"result":{}})).unwrap();
        assert!(!receive_frame(&generation, &unsolicited));
        generation.pending.lock().unwrap().late.insert(
            cancel.id,
            Late {
                identity: None,
                dispatched: true,
                expires: tokio::time::Instant::now() + Duration::from_secs(1),
                kind: LateKind::Cancel,
            },
        );
        let cancelled = serde_json::to_vec(
            &json!({"id":frame.id,"error":{"code":"cancelled","message":"untrusted"}}),
        )
        .unwrap();
        assert!(receive_frame(&generation, &cancelled));
        assert!(receive_frame(&generation, &unsolicited));
        assert!(!receive_frame(&generation, &cancelled));
        assert!(generation.pending.lock().unwrap().late.is_empty());
    }

    #[tokio::test]
    async fn full_cancel_queue_and_late_limit_retire_generation() {
        for late_full in [false, true] {
            let (generation, _receiver) = generation();
            let (cancelled_id, other_id) = (test_wire_id(), test_wire_id());
            if late_full {
                let mut pending = generation.pending.lock().unwrap();
                for _ in 0..MAX_LATE {
                    pending.late.insert(
                        test_wire_id(),
                        Late {
                            identity: None,
                            dispatched: true,
                            expires: tokio::time::Instant::now() + Duration::from_secs(1),
                            kind: LateKind::Request,
                        },
                    );
                }
            } else {
                for _ in 0..QUEUE_CAPACITY {
                    let (_slot, _bytes) = generation.try_reserve(0).unwrap();
                    generation
                        .writer
                        .try_send(Frame {
                            id: test_wire_id(),
                            bytes: vec![],
                            cancellation: false,
                            fence: None,
                            deadline: tokio::time::Instant::now() + Duration::from_secs(1),
                            _slot,
                            _bytes,
                        })
                        .unwrap();
                }
            }
            let (answer, receiver) = oneshot::channel();
            generation.pending.lock().unwrap().calls.insert(
                cancelled_id,
                Pending {
                    answer,
                    dispatched: true,
                    shutdown: false,
                    identity: None,
                },
            );
            let (other, other_receiver) = oneshot::channel();
            generation.pending.lock().unwrap().calls.insert(
                other_id,
                Pending {
                    answer: other,
                    dispatched: true,
                    shutdown: false,
                    identity: None,
                },
            );
            generation.cancel(cancelled_id);
            assert!(generation.retired.load(Ordering::SeqCst));
            assert!(receiver.await.is_err());
            assert_eq!(other_receiver.await.unwrap(), Err(ForgeError::Transport));
            let pending = generation.pending.lock().unwrap();
            assert!(pending.calls.is_empty());
            assert!(pending.late.is_empty());
        }
    }

    #[tokio::test]
    async fn blocked_writer_expires_and_retires_pending_calls() {
        let (generation, receiver) = generation();
        let (writer, _unread) = tokio::io::duplex(8);
        let task = tokio::spawn(writer_task(generation.clone(), writer, receiver));
        let id = test_wire_id();
        let (answer, result) = oneshot::channel();
        generation.pending.lock().unwrap().calls.insert(
            id,
            Pending {
                answer,
                dispatched: false,
                shutdown: false,
                identity: None,
            },
        );
        let (_slot, _bytes) = generation.try_reserve(4096).unwrap();
        generation
            .writer
            .send(Frame {
                id,
                bytes: vec![b'x'; 4096],
                cancellation: false,
                fence: None,
                deadline: tokio::time::Instant::now() + Duration::from_millis(50),
                _slot,
                _bytes,
            })
            .await
            .unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), result)
                .await
                .unwrap()
                .unwrap(),
            Err(ForgeError::Transport)
        );
        task.await.unwrap();
        assert!(generation.retired.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn blocked_shutdown_write_retires_the_generation_at_its_deadline() {
        let (generation, receiver) = generation();
        let (writer, _unread) = tokio::io::duplex(1);
        let task = tokio::spawn(writer_task(generation.clone(), writer, receiver));
        let (answer, other) = oneshot::channel();
        generation.pending.lock().unwrap().calls.insert(
            test_wire_id(),
            Pending {
                answer,
                dispatched: true,
                shutdown: false,
                identity: None,
            },
        );
        let result = tokio::time::timeout(
            Duration::from_secs(1),
            generation.call(
                "shutdown",
                json!({}),
                tokio::time::Instant::now() + Duration::from_millis(50),
            ),
        )
        .await
        .expect("blocked control write must finish");
        assert_eq!(result, Err(ForgeError::Transport));
        assert_eq!(other.await.unwrap(), Err(ForgeError::Transport));
        task.await.unwrap();
        assert!(generation.retired.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn expired_queued_request_is_skipped_without_retiring_writer() {
        let (generation, receiver) = generation();
        let (writer, mut peer) = tokio::io::duplex(128);
        let (expired_id, live_id) = (test_wire_id(), test_wire_id());
        let (expired_answer, expired_result) = oneshot::channel();
        let (live_answer, live_result) = oneshot::channel();
        {
            let mut pending = generation.pending.lock().unwrap();
            pending.calls.insert(
                expired_id,
                Pending {
                    answer: expired_answer,
                    dispatched: false,
                    shutdown: false,
                    identity: None,
                },
            );
            pending.calls.insert(
                live_id,
                Pending {
                    answer: live_answer,
                    dispatched: false,
                    shutdown: false,
                    identity: None,
                },
            );
        }
        for (id, bytes, deadline) in [
            (
                expired_id,
                b"expired\n".to_vec(),
                tokio::time::Instant::now(),
            ),
            (
                live_id,
                b"live\n".to_vec(),
                tokio::time::Instant::now() + Duration::from_secs(5),
            ),
        ] {
            let (_slot, _bytes) = generation.try_reserve(bytes.len()).unwrap();
            generation
                .writer
                .send(Frame {
                    id,
                    bytes,
                    cancellation: false,
                    fence: None,
                    deadline,
                    _slot,
                    _bytes,
                })
                .await
                .unwrap();
        }
        let task = tokio::spawn(writer_task(generation.clone(), writer, receiver));
        assert_eq!(expired_result.await.unwrap(), Err(ForgeError::Timeout));
        let mut bytes = [0; 5];
        tokio::time::timeout(Duration::from_secs(1), peer.read_exact(&mut bytes))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&bytes, b"live\n");
        assert!(receive_frame(
            &generation,
            &serde_json::to_vec(&json!({"id": live_id, "result": {}})).unwrap()
        ));
        assert_eq!(live_result.await.unwrap(), Ok(json!({})));
        assert!(!generation.retired.load(Ordering::SeqCst));
        generation.retire(ForgeError::Transport);
        task.await.unwrap();
    }

    async fn delayed_start_with_blocked_writer(cancel_before_deadline: bool) {
        use tokio::io::{AsyncBufReadExt, BufReader};

        let timeout = Duration::from_secs(2);
        let backend = HelperBackend::new(HelperConfig {
            program: "unused".into(),
            args: vec![],
            initialize: json!({}),
            timeout,
            initialization_timeout: None,
            run_as_node: false,
        });
        let (mut generation, receiver) = generation();
        let state = Arc::get_mut(&mut generation).unwrap();
        state.owner = Arc::downgrade(&backend.inner);
        state.timeout = timeout;
        *backend.inner.machine.lock().unwrap() = Machine::Starting(generation.clone());
        let (writer, peer) = tokio::io::duplex(128);
        let mut peer = BufReader::new(peer);
        let (reader, mut responses) = tokio::io::duplex(128);
        let writer_task = tokio::spawn(writer_task(generation.clone(), writer, receiver));
        let reader_task = tokio::spawn(reader_task(generation.clone(), reader));
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "github.com".into(),
            repository: format!("owner/{}", "r".repeat(1024)),
            number: std::num::NonZeroU32::new(1).unwrap(),
        };
        let deadline = tokio::time::Instant::now() + timeout;
        let mut first = Box::pin(backend.read_pull_request(&request));
        assert!(poll!(first.as_mut()).is_pending());
        let initialize = tokio::spawn(initialize_generation(
            generation.clone(),
            json!({"protocol": 1, "driver": "fake"}),
            deadline,
        ));
        let mut frame = Vec::new();
        tokio::time::timeout(Duration::from_secs(1), peer.read_until(b'\n', &mut frame))
            .await
            .unwrap()
            .unwrap();
        let init: Value = serde_json::from_slice(&frame).unwrap();
        assert_eq!(init["method"], "initialize");
        let mut status = generation.status.subscribe();

        // Hold the actual initialize response for half the budget, then block a larger
        // request on the bounded in-process pipe. The second call gets its own budget.
        tokio::time::sleep(Duration::from_secs(1)).await;
        let mut reply = serde_json::to_vec(&json!({
            "id": init["id"], "result": {"protocol": 1, "driver": "fake"}
        }))
        .unwrap();
        reply.push(b'\n');
        responses.write_all(&reply).await.unwrap();
        tokio::time::timeout(Duration::from_millis(500), async {
            loop {
                if matches!(*status.borrow_and_update(), Status::Ready) {
                    break;
                }
                status.changed().await.unwrap();
            }
        })
        .await
        .expect("initialize response must make the generation ready");
        assert!(poll!(first.as_mut()).is_pending());
        tokio::time::timeout(Duration::from_secs(1), peer.read_exact(&mut [0]))
            .await
            .unwrap()
            .unwrap();
        let mut second = Box::pin(backend.read_pull_request(&request));
        assert!(poll!(second.as_mut()).is_pending());
        assert_eq!(generation.pending.lock().unwrap().calls.len(), 2);

        let second = if cancel_before_deadline {
            drop(first);
            {
                let pending = generation.pending.lock().unwrap();
                assert_eq!(pending.late.len(), 2);
                assert_eq!(pending.calls.len(), 1);
            }
            tokio::time::timeout(Duration::from_millis(1500), second).await
        } else {
            let (first, second) = tokio::join!(
                first,
                tokio::time::timeout(Duration::from_millis(1500), second)
            );
            assert!(matches!(
                first.unwrap_err().downcast_ref::<ForgeError>(),
                Some(ForgeError::Timeout | ForgeError::Transport)
            ));
            second
        };
        assert_eq!(
            second
                .expect("the first writer deadline must unblock the second call")
                .unwrap_err()
                .downcast_ref::<ForgeError>(),
            Some(&ForgeError::Transport)
        );
        assert!(generation.retired.load(Ordering::SeqCst));
        assert!(generation.pending.lock().unwrap().late.is_empty());
        writer_task.await.unwrap();
        drop(responses);
        reader_task.await.unwrap();
        initialize.await.unwrap();
    }

    #[tokio::test]
    async fn delayed_start_does_not_extend_a_blocked_writer_deadline() {
        delayed_start_with_blocked_writer(false).await;
    }

    #[tokio::test]
    async fn cancelling_after_delayed_start_does_not_trap_other_calls() {
        delayed_start_with_blocked_writer(true).await;
    }

    async fn cancelled_call() -> (Arc<Generation>, u64, u64) {
        let (generation, mut receiver) = generation();
        generation.status.send_replace(Status::Ready);
        let mut call = Box::pin(generation.call(
            "pr.get",
            json!({}),
            tokio::time::Instant::now() + generation.timeout,
        ));
        assert!(poll!(call.as_mut()).is_pending());
        let request = receiver.recv().await.unwrap();
        generation
            .pending
            .lock()
            .unwrap()
            .calls
            .get_mut(&request.id)
            .unwrap()
            .dispatched = true;
        drop(call);
        let cancel = receiver.recv().await.unwrap();
        generation
            .pending
            .lock()
            .unwrap()
            .late
            .get_mut(&cancel.id)
            .unwrap()
            .dispatched = true;
        (generation, request.id, cancel.id)
    }

    async fn assert_bad_cancel_ack_retires(response: Value) {
        let (generation, _request_id, cancel_id) = cancelled_call().await;
        let (answer, result) = oneshot::channel();
        generation.pending.lock().unwrap().calls.insert(
            test_wire_id(),
            Pending {
                answer,
                dispatched: true,
                shutdown: false,
                identity: None,
            },
        );
        let (reader, mut peer) = tokio::io::duplex(1024);
        let reader_task = tokio::spawn(reader_task(generation.clone(), reader));
        let mut frame = json!({"id": cancel_id});
        frame
            .as_object_mut()
            .unwrap()
            .extend(response.as_object().unwrap().clone());
        let mut bytes = serde_json::to_vec(&frame).unwrap();
        bytes.push(b'\n');
        peer.write_all(&bytes).await.unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_millis(300), result)
                .await
                .expect("bad cancellation acknowledgement must retire the generation")
                .unwrap(),
            Err(ForgeError::Transport)
        );
        drop(peer);
        reader_task.await.unwrap();
        assert!(generation.retired.load(Ordering::SeqCst));
        assert!(matches!(
            *generation.status.borrow(),
            Status::Dead(ForgeError::Transport)
        ));
    }

    #[tokio::test]
    async fn invalid_cancel_ack_retires_generation() {
        for result in [json!(null), json!([]), json!("bad"), json!({"extra": true})] {
            assert_bad_cancel_ack_retires(json!({"result": result})).await;
        }
    }

    #[tokio::test]
    async fn failed_cancel_ack_retires_generation() {
        for code in ["busy", "transport", "not_found"] {
            assert_bad_cancel_ack_retires(json!({"error": {"code": code, "message": "fixed"}}))
                .await;
        }
    }

    #[tokio::test]
    async fn valid_cancel_ack_and_late_get_leave_generation_ready() {
        let (generation, request_id, cancel_id) = cancelled_call().await;
        let other_id = test_wire_id();
        let (answer, result) = oneshot::channel();
        generation.pending.lock().unwrap().calls.insert(
            other_id,
            Pending {
                answer,
                dispatched: true,
                shutdown: false,
                identity: None,
            },
        );
        let (reader, mut peer) = tokio::io::duplex(1024);
        let reader_task = tokio::spawn(reader_task(generation.clone(), reader));
        for frame in [
            json!({"id": request_id, "result": {"old": "read"}}),
            json!({"id": cancel_id, "result": {}}),
            json!({"id": other_id, "result": "still usable"}),
        ] {
            let mut bytes = serde_json::to_vec(&frame).unwrap();
            bytes.push(b'\n');
            peer.write_all(&bytes).await.unwrap();
        }
        assert_eq!(result.await.unwrap(), Ok(json!("still usable")));
        assert!(matches!(*generation.status.borrow(), Status::Ready));
        assert!(!generation.retired.load(Ordering::SeqCst));
        assert!(generation.pending.lock().unwrap().late.is_empty());
        generation.retire(ForgeError::Transport);
        drop(peer);
        reader_task.await.unwrap();
    }

    #[tokio::test]
    async fn reader_accepts_exact_byte_cap_and_retires_on_oversize_or_bad_utf8() {
        for invalid in [false, true] {
            let (generation, receiver) = generation();
            drop(receiver);
            let (reader, mut peer) = tokio::io::duplex(8192);
            let task = tokio::spawn(reader_task(generation.clone(), reader));
            if !invalid {
                let id = test_wire_id();
                let (answer, result) = oneshot::channel();
                generation.pending.lock().unwrap().calls.insert(
                    id,
                    Pending {
                        answer,
                        dispatched: true,
                        shutdown: false,
                        identity: None,
                    },
                );
                let prefix = format!("{{\"id\":{id},\"result\":\"").into_bytes();
                let suffix = b"\"}";
                let mut frame = prefix;
                frame.resize(FRAME_MAX - suffix.len(), b'x');
                frame.extend_from_slice(suffix);
                assert_eq!(frame.len(), FRAME_MAX);
                frame.push(b'\n');
                peer.write_all(&frame).await.unwrap();
                assert!(result.await.unwrap().is_ok());
                let _ = peer.write_all(&vec![b'x'; FRAME_MAX + 1]).await;
            } else {
                peer.write_all(&[b'{', 0xff, b'}', b'\n']).await.unwrap();
            }
            drop(peer);
            tokio::time::timeout(Duration::from_secs(1), task)
                .await
                .unwrap()
                .unwrap();
            assert!(generation.retired.load(Ordering::SeqCst));
        }
    }

    #[tokio::test]
    async fn helper_error_message_is_never_exposed() {
        let (generation, _receiver) = generation();
        let id = test_wire_id();
        let (answer, result) = oneshot::channel();
        generation.pending.lock().unwrap().calls.insert(
            id,
            Pending {
                answer,
                dispatched: true,
                shutdown: false,
                identity: None,
            },
        );
        let frame = serde_json::to_vec(
            &json!({"id":id,"error":{"code":"transport","message":"credential-canary"}}),
        )
        .unwrap();
        assert!(receive_frame(&generation, &frame));
        let error = result.await.unwrap().unwrap_err();
        assert_eq!(error, ForgeError::Transport);
        assert!(!format!("{error:?} {error}").contains("credential-canary"));
    }
}

#[cfg(test)]
mod credential_writer_tests {
    use super::*;
    use crate::forge::credentials::{
        CredentialMaterial, CredentialMetadata, CredentialSource, CredentialStore, SecretKind,
    };
    use futures_util::poll;
    use tokio::io::AsyncReadExt;

    fn generation() -> (Arc<Generation>, mpsc::Receiver<Frame>) {
        let (writer, receiver) = mpsc::channel(QUEUE_CAPACITY + 1);
        let (status, _) = watch::channel(Status::Ready);
        let (stop, _) = watch::channel(false);
        (
            Arc::new(Generation {
                owner: Weak::new(),
                pending: Mutex::new(PendingState {
                    calls: HashMap::new(),
                    late: HashMap::new(),
                }),
                writer,
                frame_slots: Arc::new(Semaphore::new(QUEUE_CAPACITY)),
                frame_bytes: Arc::new(Semaphore::new(QUEUE_BYTES)),
                shutdown_slot: Arc::new(Semaphore::new(1)),
                shutdown_bytes: Arc::new(Semaphore::new(SHUTDOWN_BYTES)),
                status,
                stop,
                reader_done: watch::channel(false).0,
                retired: AtomicBool::new(false),
                closing: AtomicBool::new(false),
                timeout: Duration::from_secs(5),
                restored: Mutex::new(HashSet::new()),
                refusal_sequences: Mutex::new(HashMap::new()),
                snapshot_revisions: Mutex::new(HashMap::new()),
            }),
            receiver,
        )
    }
    fn metadata() -> CredentialMetadata {
        CredentialMetadata {
            provider: "github".into(),
            origin: "https://github.com".into(),
            account: Some("fixture".into()),
            secret_kind: None,
        }
    }
    fn scratch() -> tempfile::TempDir {
        let path = crate::forge::test_home().join(".cache/goat2/scratch/forge");
        std::fs::create_dir_all(&path).unwrap();
        tempfile::Builder::new()
            .prefix("writer-")
            .tempdir_in(path)
            .unwrap()
    }

    /// The Gitea account probe sends the token only on a Forgejo credential for its own origin and
    /// accepts only an authenticated Forgejo answer for that exact host.
    #[tokio::test]
    async fn forgejo_token_account_reads_only_an_authenticated_answer_for_its_host() {
        let status = |auth: &str, host: &str| {
            json!([{"kind":"github","label":"GitHub","status":"missing","version":null,"installHint":"x","detail":null,
                "auth":{"status":"unknown","account":null,"host":null,"detail":null}},
                {"kind":"forgejo","label":"Forgejo / Gitea","status":"available","version":null,"installHint":"x","detail":null,
                "auth":{"status":auth,"account":"alice","host":host,"detail":null}}])
        };
        for (reply, expected) in [
            (status("authenticated", "gitea.local:3000"), Some("alice")),
            (status("authenticated", "other.test"), None),
            (status("unauthenticated", "gitea.local:3000"), None),
        ] {
            let (generation, mut receiver) = generation();
            let backend = Arc::new(HelperBackend::new(HelperConfig {
                program: "unused".into(),
                args: vec![],
                initialize: json!({}),
                timeout: Duration::from_secs(5),
                initialization_timeout: None,
                run_as_node: false,
            }));
            *backend.inner.machine.lock().unwrap() = Machine::Ready(generation.clone());
            let token = SecretValue::new("CANARY-gitea-probe");
            let mut probe =
                Box::pin(backend.forgejo_token_account("http://gitea.local:3000", &token));
            assert!(poll!(probe.as_mut()).is_pending());
            let frame = receiver.recv().await.unwrap();
            let request: Value = serde_json::from_slice(&frame.bytes).unwrap();
            assert_eq!(request["method"], "forge.providers");
            let credential = &request["params"]["credential"];
            assert_eq!(credential["provider"], "forgejo");
            assert_eq!(credential["origin"], "http://gitea.local:3000");
            assert_eq!(credential["account"], Value::Null);
            assert_eq!(credential["value"], "CANARY-gitea-probe");
            generation
                .pending
                .lock()
                .unwrap()
                .calls
                .get_mut(&frame.id)
                .unwrap()
                .dispatched = true;
            assert!(receive_frame(
                &generation,
                serde_json::to_vec(&json!({"id": frame.id, "result": reply}))
                    .unwrap()
                    .as_slice()
            ));
            assert_eq!(probe.await.ok().as_deref(), expected);
        }
    }

    #[tokio::test]
    async fn cli_source_and_read_frames_never_carry_token() {
        let (generation, mut receiver) = generation();
        let backend = Arc::new(HelperBackend::new(HelperConfig {
            program: "unused".into(),
            args: vec![],
            initialize: json!({}),
            timeout: Duration::from_secs(5),
            initialization_timeout: None,
            run_as_node: false,
        }));
        *backend.inner.machine.lock().unwrap() = Machine::Ready(generation.clone());
        let source = GitLabCliCredentialSource::new(
            backend.clone(),
            "/repo".into(),
            "https://example.test".into(),
            None,
        );
        let mut lookup = Box::pin(source.snapshot());
        assert!(poll!(lookup.as_mut()).is_pending());
        let frame = receiver.recv().await.unwrap();
        let request: Value = serde_json::from_slice(&frame.bytes).unwrap();
        assert_eq!(request["method"], "credential.gitlab_cli");
        assert!(!String::from_utf8_lossy(&frame.bytes).contains("CANARY-cli"));
        generation
            .pending
            .lock()
            .unwrap()
            .calls
            .get_mut(&frame.id)
            .unwrap()
            .dispatched = true;
        let fingerprint = format!("glab-cli:{}", "a".repeat(64));
        assert!(receive_frame(&generation, serde_json::to_vec(&json!({"id":frame.id,"result":{
            "provider":"gitlab", "origin":"https://example.test", "account":"alice", "sourceFingerprint":fingerprint
        }})).unwrap().as_slice()));
        let snapshot = lookup.await.unwrap();
        assert!(snapshot.value().is_none());
        assert!(!format!("{snapshot:?}").contains("glab-cli:"));
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "example.test".into(),
            repository: "team/repo".into(),
            number: 1.try_into().unwrap(),
        };
        let context = ExecutionContext {
            execution: "machine".into(),
            operation: ForgeOperation::PullRequestSummary,
        };
        let fence = DispatchFence {
            snapshot: snapshot.clone(),
            state: Arc::new(Mutex::new(super::super::State::default())),
            invalidated: Arc::new(AtomicBool::new(false)),
        };
        let mut read = backend
            .dispatch_operation(
                &request,
                &context,
                snapshot.identity(),
                snapshot.value(),
                fence,
            )
            .unwrap();
        assert!(poll!(read.as_mut()).is_pending());
        let frame = receiver.recv().await.unwrap();
        let json: Value = serde_json::from_slice(&frame.bytes).unwrap();
        assert_eq!(json["params"]["credential"]["source"], "glab-cli");
        assert!(json["params"]["credential"].get("value").is_none());
        assert!(!format!("{frame:?}").contains("CANARY-cli"));
        assert!(!String::from_utf8_lossy(&frame.bytes).contains("CANARY-cli"));
        generation
            .pending
            .lock()
            .unwrap()
            .calls
            .get_mut(&frame.id)
            .unwrap()
            .dispatched = true;
        assert!(receive_frame(
            &generation,
            serde_json::to_vec(
                &json!({"id":frame.id,"error":{"code":"unavailable","message":"CANARY-cli"}})
            )
            .unwrap()
            .as_slice()
        ));
        let error = read.await.unwrap_err();
        assert!(!format!("{error:?} {error}").contains("CANARY-cli"));
    }

    #[tokio::test]
    async fn bitbucket_kind_is_serialized_on_the_private_frame() {
        let (generation, mut receiver) = generation();
        let backend = HelperBackend::new(HelperConfig {
            program: "unused".into(),
            args: vec![],
            initialize: json!({}),
            timeout: Duration::from_secs(5),
            initialization_timeout: None,
            run_as_node: false,
        });
        *backend.inner.machine.lock().unwrap() = Machine::Ready(generation.clone());
        for kind in [SecretKind::ApiToken, SecretKind::AccessToken] {
            let snapshot = CredentialSnapshot::external(
                CredentialMetadata {
                    provider: "bitbucket".into(),
                    origin: "https://example.test".into(),
                    account: Some("same@example.test".into()),
                    secret_kind: Some(kind),
                },
                SecretValue::new("CANARY-kind"),
            )
            .unwrap();
            let request = PullRequestRef {
                cwd: "/repo".into(),
                host: "example.test".into(),
                repository: "team/repo".into(),
                number: 1.try_into().unwrap(),
            };
            let context = ExecutionContext {
                execution: "machine".into(),
                operation: ForgeOperation::PullRequestSummary,
            };
            let fence = DispatchFence {
                snapshot: snapshot.clone(),
                state: Arc::new(Mutex::new(super::super::State::default())),
                invalidated: Arc::new(AtomicBool::new(false)),
            };
            let mut read = backend
                .dispatch_operation(
                    &request,
                    &context,
                    snapshot.identity(),
                    snapshot.value(),
                    fence,
                )
                .unwrap();
            assert!(poll!(read.as_mut()).is_pending());
            let frame = receiver.recv().await.unwrap();
            let json: Value = serde_json::from_slice(&frame.bytes).unwrap();
            assert_eq!(
                json["params"]["credential"]["secretKind"],
                serde_json::to_value(kind).unwrap()
            );
            generation
                .pending
                .lock()
                .unwrap()
                .calls
                .get_mut(&frame.id)
                .unwrap()
                .dispatched = true;
            assert!(receive_frame(
                &generation,
                serde_json::to_vec(
                    &json!({"id":frame.id,"error":{"code":"unavailable","message":"fixed"}})
                )
                .unwrap()
                .as_slice()
            ));
            assert!(read.await.is_err());
        }
    }

    struct GatedWriter {
        ready: Arc<AtomicBool>,
        entered: Arc<tokio::sync::Notify>,
        waker: Arc<Mutex<Option<std::task::Waker>>>,
        received: Arc<Mutex<Vec<u8>>>,
    }
    impl AsyncWrite for GatedWriter {
        fn poll_write(
            self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            bytes: &[u8],
        ) -> std::task::Poll<std::io::Result<usize>> {
            if !self.ready.load(Ordering::SeqCst) {
                *self.waker.lock().unwrap() = Some(cx.waker().clone());
                self.entered.notify_one();
                return std::task::Poll::Pending;
            }
            self.received.lock().unwrap().extend_from_slice(bytes);
            std::task::Poll::Ready(Ok(bytes.len()))
        }
        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn blocked_first_write_rechecks_rotation_and_disconnect_before_sending_any_byte() {
        for disconnect in [false, true] {
            let dir = scratch();
            let store = CredentialStore::open(dir.path().join("credentials")).unwrap();
            let id = store
                .create(
                    metadata(),
                    CredentialMaterial::Value(SecretValue::new("CANARY-blocked")),
                )
                .unwrap();
            let snapshot = store.source(id.clone(), None).snapshot().await.unwrap();
            let fence = DispatchFence {
                snapshot,
                state: Arc::new(Mutex::new(super::super::State::default())),
                invalidated: Arc::new(AtomicBool::new(false)),
            };
            let (generation, receiver) = generation();
            let wire_id = next_id().unwrap();
            let frame = PreparedFrame {
                id: wire_id,
                bytes: encode(
                    wire_id,
                    "pr.get",
                    json!({"credential": {"value":"CANARY-blocked"}}),
                )
                .unwrap(),
                fence: Some(fence),
                identity: None,
            };
            let mut call = Box::pin(generation.call_prepared(
                frame,
                false,
                tokio::time::Instant::now() + Duration::from_secs(5),
            ));
            assert!(poll!(call.as_mut()).is_pending());
            let ready = Arc::new(AtomicBool::new(false));
            let entered = Arc::new(tokio::sync::Notify::new());
            let waker = Arc::new(Mutex::new(None));
            let received = Arc::new(Mutex::new(Vec::new()));
            let writer = GatedWriter {
                ready: ready.clone(),
                entered: entered.clone(),
                waker: waker.clone(),
                received: received.clone(),
            };
            let task = tokio::spawn(writer_task(generation.clone(), writer, receiver));
            entered.notified().await;
            if disconnect {
                store.disconnect(&id).unwrap();
            } else {
                store
                    .rotate(
                        &id,
                        metadata(),
                        CredentialMaterial::Value(SecretValue::new("new")),
                    )
                    .unwrap();
            }
            ready.store(true, Ordering::SeqCst);
            waker.lock().unwrap().take().unwrap().wake();
            assert_eq!(call.await, Err(ForgeError::Invalidated));
            assert!(received.lock().unwrap().is_empty());
            generation.retire(ForgeError::Transport);
            task.await.unwrap();
        }
    }

    #[tokio::test]
    async fn writer_fences_current_rotated_and_disconnected_snapshots_and_redacts_debug() {
        for mode in ["current", "rotate", "disconnect"] {
            let dir = scratch();
            let store = CredentialStore::open(dir.path().join("credentials")).unwrap();
            let id = store
                .create(
                    metadata(),
                    CredentialMaterial::Value(SecretValue::new("CANARY-writer-secret")),
                )
                .unwrap();
            let snapshot = store.source(id.clone(), None).snapshot().await.unwrap();
            let state = Arc::new(Mutex::new(super::super::State::default()));
            let fence = DispatchFence {
                snapshot,
                state,
                invalidated: Arc::new(AtomicBool::new(false)),
            };
            let (generation, receiver) = generation();
            let wire_id = next_id().unwrap();
            let bytes = encode(
                wire_id,
                "pr.get",
                json!({"credential":{"value":"CANARY-writer-secret"}}),
            )
            .unwrap();
            let prepared = PreparedFrame {
                id: wire_id,
                bytes,
                fence: Some(fence),
                identity: None,
            };
            assert!(!format!("{prepared:?}").contains("CANARY-writer-secret"));
            let (slot, byte_permit) = generation.try_reserve(prepared.bytes.len()).unwrap();
            let queued = Frame {
                id: wire_id,
                bytes: prepared.bytes.clone(),
                cancellation: false,
                fence: None,
                deadline: tokio::time::Instant::now() + Duration::from_secs(5),
                _slot: slot,
                _bytes: byte_permit,
            };
            assert!(!format!("{queued:?}").contains("CANARY-writer-secret"));
            drop(queued);
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            let mut call = Box::pin(generation.call_prepared(prepared, false, deadline));
            assert!(poll!(call.as_mut()).is_pending());
            if mode == "rotate" {
                store
                    .rotate(
                        &id,
                        metadata(),
                        CredentialMaterial::Value(SecretValue::new("rotated")),
                    )
                    .unwrap();
            } else if mode == "disconnect" {
                store.disconnect(&id).unwrap();
            }
            let (writer, mut reader) = tokio::io::duplex(4096);
            let task = tokio::spawn(writer_task(generation.clone(), writer, receiver));
            if mode == "current" {
                let mut bytes = vec![0; 4096];
                let n = reader.read(&mut bytes).await.unwrap();
                assert!(
                    std::str::from_utf8(&bytes[..n])
                        .unwrap()
                        .contains("CANARY-writer-secret")
                );
                assert!(receive_frame(
                    &generation,
                    serde_json::to_string(&json!({"id":wire_id,"result":{}}))
                        .unwrap()
                        .as_bytes()
                ));
                assert_eq!(call.await, Ok(json!({})));
            } else {
                let mut probe = [0u8; 4096];
                let result = tokio::select! {
                    result = &mut call => result,
                    read = reader.read(&mut probe) => panic!("{mode} wrote {} bytes before its fence", read.unwrap()),
                };
                assert_eq!(result, Err(ForgeError::Invalidated));
                generation.retire(ForgeError::Transport);
                let mut bytes = Vec::new();
                reader.read_to_end(&mut bytes).await.unwrap();
                assert!(bytes.is_empty(), "{mode} wrote bytes");
            }
            generation.retire(ForgeError::Transport);
            task.await.unwrap();
            assert!(!format!("{:?}", ForgeError::Invalidated).contains("CANARY-writer-secret"));
        }
    }

    #[test]
    fn pause_updates_are_bounded_identity_bound_and_follow_the_helper() {
        let backend = HelperBackend::new(HelperConfig {
            program: "unused".into(),
            args: vec![],
            initialize: json!({}),
            timeout: Duration::from_secs(5),
            initialization_timeout: None,
            run_as_node: false,
        });
        let (mut generation, _receiver) = generation();
        Arc::get_mut(&mut generation).unwrap().owner = Arc::downgrade(&backend.inner);
        let snapshot =
            CredentialSnapshot::external(metadata(), SecretValue::new("CANARY-pause-secret"))
                .unwrap();
        let identity = snapshot.identity().clone();
        let long = epoch_ms() + 120_000;
        let short = long - 30_000;
        let update = |until: u64| json!({"identity": wire_identity(&identity), "mechanism": "rate-limit-backoff", "until": until});
        let pending = |id: u64| {
            let (answer, _rx) = oneshot::channel();
            generation.pending.lock().unwrap().calls.insert(
                id,
                Pending {
                    answer,
                    dispatched: true,
                    shutdown: false,
                    identity: Some(identity.clone()),
                },
            );
        };
        let receive = |id: u64, pauses: Value| {
            receive_frame(
                &generation,
                &serde_json::to_vec(&json!({"id":id, "result":{}, "pauses":pauses})).unwrap(),
            )
        };
        let id = test_wire_id();
        pending(id);
        assert!(receive(id, json!([update(long)])));
        let id = test_wire_id();
        pending(id);
        assert!(receive(id, json!([update(short)])));
        // The helper's latest report is its current state (a later answer is a later state).
        assert_eq!(
            backend
                .inner
                .pauses
                .lock()
                .unwrap()
                .get(&(identity.clone(), PauseMechanism::RateLimitBackoff)),
            Some(&short)
        );
        for malformed in [
            json!([update(long), update(long)]),
            json!([update(long), update(long), update(long)]),
            json!([{"identity":wire_identity(&identity),"mechanism":"unknown","until":long}]),
            json!([{"identity":wire_identity(&identity),"mechanism":"rate-limit-backoff","until":-1}]),
            json!([{"identity":{"provider":"forged"},"mechanism":"rate-limit-backoff","until":long}]),
            json!([{"identity":wire_identity(&identity),"mechanism":"rate-limit-backoff","until":long,"value":"CANARY-pause-secret"}]),
        ] {
            let id = test_wire_id();
            pending(id);
            assert!(!receive(id, malformed));
        }
        generation.retired.store(true, Ordering::SeqCst);
        let id = test_wire_id();
        pending(id);
        assert!(!receive(id, json!([update(long)])));
        assert_eq!(
            backend
                .inner
                .pauses
                .lock()
                .unwrap()
                .get(&(identity.clone(), PauseMechanism::RateLimitBackoff)),
            Some(&short)
        );
        assert!(
            !format!("{:?} {:?}", identity, backend.inner.pauses.lock().unwrap())
                .contains("CANARY-pause-secret")
        );
    }

    #[test]
    fn newer_snapshots_survive_reversed_responses_and_helper_restart() {
        let backend = HelperBackend::new(HelperConfig {
            program: "unused".into(),
            args: vec![],
            initialize: json!({}),
            timeout: Duration::from_secs(5),
            initialization_timeout: None,
            run_as_node: false,
        });
        let (mut running, _receiver) = generation();
        Arc::get_mut(&mut running).unwrap().owner = Arc::downgrade(&backend.inner);
        let snapshot =
            CredentialSnapshot::external(metadata(), SecretValue::new("CANARY-revision-secret"))
                .unwrap();
        let identity = snapshot.identity().clone();
        let until = epoch_ms() + 600_000;
        let send = |revision: u64, pauses: Value, cancelled: bool| {
            let id = test_wire_id();
            if cancelled {
                running.pending.lock().unwrap().late.insert(
                    id,
                    Late {
                        identity: Some(identity.clone()),
                        dispatched: true,
                        expires: tokio::time::Instant::now() + Duration::from_secs(5),
                        kind: LateKind::Request,
                    },
                );
            } else {
                let (answer, _rx) = oneshot::channel();
                running.pending.lock().unwrap().calls.insert(
                    id,
                    Pending {
                        answer,
                        dispatched: true,
                        shutdown: false,
                        identity: Some(identity.clone()),
                    },
                );
            }
            let mut frame = json!({"id": id, "snapshotRevision": revision, "pauses": pauses, "quota": [{"resource":"graphql", "limit":5000, "remaining": if revision.is_multiple_of(2) {0} else {5000}, "resetAtMs":until, "restored":false}]});
            if cancelled {
                frame["error"] = json!({"code":"cancelled", "message":"cancelled"});
            } else {
                frame["result"] = json!({});
            }
            receive_frame(&running, &serde_json::to_vec(&frame).unwrap())
        };
        let pause = |mechanism| json!({"identity": wire_identity(&identity), "mechanism": mechanism, "until": until});
        assert!(send(2, json!([pause("primary-graphql")]), false));
        assert!(send(2, json!([]), false));
        assert!(!send(0, json!([]), false));
        assert!(send(1, json!([]), false));
        assert!(send(1, json!([]), true));
        assert_eq!(
            backend.quota_report()[0].quota.as_ref().unwrap().buckets[0].remaining,
            0
        );
        assert_eq!(
            backend.quota_report()[0].pauses,
            vec![("primary-graphql", until)]
        );
        assert!(send(
            4,
            json!([pause("primary-graphql"), pause("primary-core")]),
            true
        ));
        assert!(send(3, json!([]), false));
        assert_eq!(
            backend.quota_report()[0].quota.as_ref().unwrap().buckets[0].remaining,
            0
        );
        let (mut restarted, _rx) = generation();
        Arc::get_mut(&mut restarted).unwrap().owner = Arc::downgrade(&backend.inner);
        let frame = PreparedFrame {
            id: test_wire_id(),
            bytes: serde_json::to_vec(&json!({"id": 1, "method":"pr.get", "params": {}})).unwrap(),
            fence: None,
            identity: Some(identity),
        };
        let restored: Value = serde_json::from_slice(
            &backend
                .inner
                .restore_frame(&restarted, frame)
                .unwrap()
                .bytes,
        )
        .unwrap();
        let mut mechanisms: Vec<_> = restored["params"]["pauses"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["mechanism"].as_str().unwrap())
            .collect();
        mechanisms.sort_unstable();
        assert_eq!(mechanisms, vec!["primary-core", "primary-graphql"]);
        assert!(!restored.to_string().contains("CANARY-revision-secret"));
    }

    /// A pause the helper stops reporting (it saw fresh quota) must leave the host's mirror, or the
    /// host keeps handing it back to the helper until its old deadline.
    #[test]
    fn a_pause_the_helper_no_longer_reports_is_cleared() {
        let backend = HelperBackend::new(HelperConfig {
            program: "unused".into(),
            args: vec![],
            initialize: json!({}),
            timeout: Duration::from_secs(5),
            initialization_timeout: None,
            run_as_node: false,
        });
        let (mut generation, _receiver) = generation();
        Arc::get_mut(&mut generation).unwrap().owner = Arc::downgrade(&backend.inner);
        let snapshot =
            CredentialSnapshot::external(metadata(), SecretValue::new("CANARY-lift-secret"))
                .unwrap();
        let identity = snapshot.identity().clone();
        let until = epoch_ms() + 3_600_000;
        let receive = |pauses: Value| {
            let id = test_wire_id();
            let (answer, _rx) = oneshot::channel();
            generation.pending.lock().unwrap().calls.insert(
                id,
                Pending {
                    answer,
                    dispatched: true,
                    shutdown: false,
                    identity: Some(identity.clone()),
                },
            );
            receive_frame(
                &generation,
                &serde_json::to_vec(&json!({"id":id, "result":{}, "pauses":pauses})).unwrap(),
            )
        };
        let reserve = json!({"identity": wire_identity(&identity), "mechanism": "primary-quota-reserve", "until": until});
        assert!(receive(json!([reserve])));
        assert!(
            backend
                .inner
                .pauses
                .lock()
                .unwrap()
                .contains_key(&(identity.clone(), PauseMechanism::PrimaryQuotaReserve))
        );
        assert!(receive(json!([])));
        assert_eq!(
            backend
                .inner
                .pauses
                .lock()
                .unwrap()
                .get(&(identity.clone(), PauseMechanism::PrimaryQuotaReserve)),
            None,
            "the helper's current report replaces the host's copy"
        );
    }

    /// The host keeps pauses only to restore them into a restarted helper. Sent with every request,
    /// they overwrite whatever fresh quota the running helper observed since.
    #[test]
    fn a_stored_pause_goes_only_into_the_first_request_of_a_helper_generation() {
        let backend = HelperBackend::new(HelperConfig {
            program: "unused".into(),
            args: vec![],
            initialize: json!({}),
            timeout: Duration::from_secs(5),
            initialization_timeout: None,
            run_as_node: false,
        });
        let snapshot =
            CredentialSnapshot::external(metadata(), SecretValue::new("CANARY-restore-secret"))
                .unwrap();
        let identity = snapshot.identity().clone();
        backend.inner.pauses.lock().unwrap().insert(
            (identity.clone(), PauseMechanism::PrimaryQuotaReserve),
            epoch_ms() + 3_600_000,
        );
        let frame = || PreparedFrame {
            id: test_wire_id(),
            bytes: serde_json::to_vec(&json!({"id": 1, "method": "pr.get", "params": {}})).unwrap(),
            fence: None,
            identity: Some(identity.clone()),
        };
        let sent =
            |frame: PreparedFrame| -> Value { serde_json::from_slice(&frame.bytes).unwrap() };
        let (mut running, _receiver) = generation();
        Arc::get_mut(&mut running).unwrap().owner = Arc::downgrade(&backend.inner);
        let first = sent(backend.inner.restore_frame(&running, frame()).unwrap());
        assert_eq!(
            first["params"]["pauses"][0]["mechanism"],
            "primary-quota-reserve"
        );
        // Until the helper answers, every request carries them: the first may be refused or
        // cancelled before it ran, and a concurrent one must not run without them.
        let concurrent = sent(backend.inner.restore_frame(&running, frame()).unwrap());
        assert_eq!(
            concurrent["params"]["pauses"][0]["mechanism"],
            "primary-quota-reserve"
        );
        let id = test_wire_id();
        let (answer, _rx) = oneshot::channel();
        running.pending.lock().unwrap().calls.insert(
            id,
            Pending {
                answer,
                dispatched: true,
                shutdown: false,
                identity: Some(identity.clone()),
            },
        );
        let until = epoch_ms() + 3_600_000;
        assert!(receive_frame(
            &running,
            &serde_json::to_vec(&json!({"id": id, "result": {}, "pauses": [{"identity": wire_identity(&identity), "mechanism": "primary-quota-reserve", "until": until}]})).unwrap(),
        ));
        let second = sent(backend.inner.restore_frame(&running, frame()).unwrap());
        assert!(
            second["params"].get("pauses").is_none(),
            "a running helper keeps its own pause state: {second}"
        );
        // A restarted helper gets the stored pause once more.
        let (restarted, _receiver) = generation();
        let third = sent(backend.inner.restore_frame(&restarted, frame()).unwrap());
        assert_eq!(
            third["params"]["pauses"][0]["mechanism"],
            "primary-quota-reserve"
        );
    }

    #[test]
    fn quota_reports_are_kept_per_credential_and_malformed_ones_refused() {
        let backend = HelperBackend::new(HelperConfig {
            program: "unused".into(),
            args: vec![],
            initialize: json!({}),
            timeout: Duration::from_secs(5),
            initialization_timeout: None,
            run_as_node: false,
        });
        let (mut generation, _receiver) = generation();
        Arc::get_mut(&mut generation).unwrap().owner = Arc::downgrade(&backend.inner);
        let snapshot =
            CredentialSnapshot::external(metadata(), SecretValue::new("CANARY-quota-secret"))
                .unwrap();
        let identity = snapshot.identity().clone();
        let until = epoch_ms() + 600_000;
        let receive = |extra: Value| {
            let id = test_wire_id();
            let (answer, _rx) = oneshot::channel();
            generation.pending.lock().unwrap().calls.insert(
                id,
                Pending {
                    answer,
                    dispatched: true,
                    shutdown: false,
                    identity: Some(identity.clone()),
                },
            );
            let mut frame = json!({"id": id, "result": {}});
            for (key, value) in extra.as_object().unwrap() {
                frame[key] = value.clone();
            }
            receive_frame(&generation, &serde_json::to_vec(&frame).unwrap())
        };
        let bucket = |resource: &str, remaining: u64| json!({"resource": resource, "limit": 5000, "remaining": remaining, "resetAtMs": until, "restored": false});
        assert!(receive(json!({
            "pauses": [{"identity": wire_identity(&identity), "mechanism": "primary-quota-reserve", "until": until}],
            "quota": [bucket("core", 100), bucket("graphql", 4948)],
        })));
        #[derive(Clone)]
        struct Capture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
        impl std::io::Write for Capture {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let captured = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let writer = Capture(captured.clone());
        let subscriber = tracing_subscriber::fmt()
            .without_time()
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        let refusal = json!({"refusals": [{"sequence": 1, "operation": "getIssue", "status": 403, "resource": "core", "hasRetryAfter": false, "hasReset": true, "kind": "secondary", "attempt": 1, "until": until}]});
        tracing::subscriber::with_default(subscriber, || {
            assert!(receive(refusal.clone()));
            assert!(receive(refusal));
        });
        let log = String::from_utf8(captured.lock().unwrap().clone()).unwrap();
        assert_eq!(log.matches("GitHub rate limit refusal").count(), 1);
        for field in [
            "getIssue",
            "403",
            "core",
            "secondary",
            "attempt=1",
            "has_retry_after=false",
            "has_reset=true",
        ] {
            assert!(log.contains(field), "missing {field} in {log}");
        }
        assert!(log.contains(&until.to_string()));
        assert!(!log.contains("CANARY-quota-secret"));
        let reports = backend.quota_report();
        assert_eq!(reports.len(), 1);
        let report = &reports[0];
        assert_eq!(report.identity, identity);
        assert_eq!(report.refusals.len(), 1);
        assert_eq!(report.refusals[0].operation, "getIssue");
        assert_eq!(report.refusals[0].status, 403);
        assert_eq!(report.refusals[0].kind, "secondary");
        assert_eq!(report.refusals[0].attempt, 1);
        assert_eq!(report.refusals[0].until, until);
        assert_eq!(report.pauses, vec![("primary-quota-reserve", until)]);
        let buckets = &report.quota.as_ref().unwrap().buckets;
        assert_eq!(
            buckets
                .iter()
                .map(|b| (b.resource.as_str(), b.remaining))
                .collect::<Vec<_>>(),
            vec![("core", 100), ("graphql", 4948)]
        );
        assert!(receive(json!({
            "pauses": [
                {"identity": wire_identity(&identity), "mechanism": "primary-search", "until": until},
                {"identity": wire_identity(&identity), "mechanism": "reserve-core", "until": until}
            ],
            "quota": [bucket("core", 100), bucket("graphql", 4948), bucket("search", 0), bucket("code_search", 8)]
        })));
        let updated = backend.quota_report();
        assert_eq!(
            updated[0].pauses,
            vec![("primary-search", until), ("reserve-core", until)]
        );
        assert_eq!(updated[0].quota.as_ref().unwrap().buckets.len(), 4);
        for malformed in [
            json!({"quota": [bucket("bogus", 1)]}),
            json!({"quota": [bucket("core", 1), bucket("core", 2)]}),
            json!({"quota": [{"resource": "core", "limit": 1, "remaining": 1, "resetAtMs": until, "restored": false, "value": "CANARY-quota-secret"}]}),
            json!({"quota": {"core": 1}}),
            json!({"refusals": [{"sequence": 2, "operation": "https://evil/secret", "status": 403, "resource": "core", "hasRetryAfter": false, "hasReset": true, "kind": "secondary", "attempt": 1, "until": until}]}),
            json!({"other": []}),
        ] {
            assert!(!receive(malformed));
        }
        let late_id = test_wire_id();
        generation.pending.lock().unwrap().late.insert(
            late_id,
            Late {
                identity: Some(identity.clone()),
                dispatched: true,
                expires: tokio::time::Instant::now() + Duration::from_secs(5),
                kind: LateKind::Request,
            },
        );
        let late = json!({"id": late_id, "error": {"code": "cancelled", "message": "cancelled"}, "refusals": [{"sequence": 2, "operation": "getIssue", "status": 403, "resource": "core", "hasRetryAfter": false, "hasReset": false, "kind": "secondary", "attempt": 2, "until": until}], "pauses": [{"identity": wire_identity(&identity), "mechanism": "rate-limit-backoff", "until": until}]});
        assert!(receive_frame(
            &generation,
            &serde_json::to_vec(&late).unwrap()
        ));
        assert_eq!(backend.quota_report()[0].refusals.len(), 2);
        assert!(
            backend.quota_report()[0]
                .pauses
                .contains(&("rate-limit-backoff", until))
        );
        // A stale canceled response must not resurrect a pause a newer response cleared.
        assert!(receive(json!({"pauses": []})));
        let stale_id = test_wire_id();
        generation.pending.lock().unwrap().late.insert(
            stale_id,
            Late {
                identity: Some(identity.clone()),
                dispatched: true,
                expires: tokio::time::Instant::now() + Duration::from_secs(5),
                kind: LateKind::Request,
            },
        );
        let stale = json!({"id": stale_id, "error": {"code": "cancelled", "message": "cancelled"}, "refusals": [{"sequence": 1, "operation": "getIssue", "status": 403, "resource": "core", "hasRetryAfter": false, "hasReset": true, "kind": "secondary", "attempt": 1, "until": until}], "pauses": [{"identity": wire_identity(&identity), "mechanism": "rate-limit-backoff", "until": until}]});
        assert!(receive_frame(
            &generation,
            &serde_json::to_vec(&stale).unwrap()
        ));
        assert!(backend.quota_report()[0].pauses.is_empty());
        assert!(!format!("{:?}", backend.quota_report()).contains("CANARY-quota-secret"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn spawn_propagates_electron_run_as_node_only_when_configured() {
        for run_as_node in [true, false] {
            let backend = HelperBackend::new(HelperConfig {
                program: PathBuf::from("/bin/sh"),
                args: vec![
                    OsString::from("-c"),
                    OsString::from("printf '%s' \"${ELECTRON_RUN_AS_NODE-UNSET}\""),
                ],
                initialize: json!({}),
                timeout: Duration::from_secs(10),
                initialization_timeout: None,
                run_as_node,
            });
            let (_generation, mut child, stdin, mut stdout, _rx) = backend.inner.spawn().unwrap();
            drop(stdin);
            let mut output = String::new();
            tokio::time::timeout(Duration::from_secs(10), stdout.read_to_string(&mut output))
                .await
                .expect("helper stdout deadline")
                .expect("helper stdout read");
            let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
                .await
                .expect("helper exit deadline")
                .expect("helper wait");
            assert!(status.success(), "helper exited with {status}");
            if run_as_node {
                assert_eq!(output, "1");
            } else {
                assert_eq!(output, "UNSET");
            }
        }
    }

    #[cfg(unix)]
    thread_local! {
        static FORKS_ON_THIS_THREAD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[cfg(unix)]
    unsafe extern "C" fn count_fork_on_this_thread() {
        FORKS_ON_THIS_THREAD.with(|forks| forks.set(forks.get() + 1));
    }

    /// Forks made by the calling thread from now on. `fork` runs `pthread_atfork` prepare
    /// handlers in the forking thread; `posix_spawn` never runs them.
    #[cfg(unix)]
    fn forks_on_this_thread() -> usize {
        static REGISTER: std::sync::Once = std::sync::Once::new();
        REGISTER.call_once(|| {
            // SAFETY: the handler only bumps a const-initialized thread-local counter.
            let result =
                unsafe { libc::pthread_atfork(Some(count_fork_on_this_thread), None, None) };
            assert_eq!(result, 0, "pthread_atfork");
        });
        FORKS_ON_THIS_THREAD.with(std::cell::Cell::get)
    }

    /// A helper that runs until its stdin closes.
    #[cfg(unix)]
    fn waiting_helper() -> Arc<HelperBackend> {
        Arc::new(HelperBackend::new(HelperConfig {
            program: PathBuf::from("/bin/sh"),
            args: vec![OsString::from("-c"), OsString::from("exec cat")],
            initialize: json!({}),
            timeout: Duration::from_secs(10),
            initialization_timeout: None,
            run_as_node: false,
        }))
    }

    /// Starts the waiting helper on the calling thread, reads its group and nice value while it
    /// runs, then stops it by closing stdin and returns the nice value.
    #[cfg(unix)]
    async fn running_helper_nice(backend: &HelperBackend) -> i32 {
        let (_generation, mut child, stdin, _stdout, _rx) = backend.inner.spawn().unwrap();
        let pid = child.id().unwrap();
        // SAFETY: plain syscalls reading our own running, unreaped child.
        let (group, nice) = unsafe {
            *errno_location() = 0;
            let nice = libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t);
            assert!(nice != -1 || *errno_location() == 0, "getpriority failed");
            (libc::getpgid(pid as libc::pid_t), nice)
        };
        assert_eq!(
            group, pid as libc::pid_t,
            "helper leads its own process group"
        );
        drop(stdin);
        let status = tokio::time::timeout(Duration::from_secs(10), child.wait())
            .await
            .expect("helper exit deadline")
            .expect("helper wait");
        assert!(status.success(), "helper exited with {status}");
        nice
    }

    #[cfg(unix)]
    fn own_nice() -> i32 {
        // SAFETY: plain syscall; getpriority can legitimately return -1, so errno is checked.
        unsafe {
            *errno_location() = 0;
            let nice = libc::getpriority(libc::PRIO_PROCESS, 0);
            assert!(nice != -1 || *errno_location() == 0, "getpriority failed");
            nice
        }
    }

    /// A `pre_exec` hook makes std fork and exec instead of `posix_spawn`; on macOS such a fork
    /// can abort the child in `_notify_fork_child` under parallel load (backlog P1 "pre_exec
    /// forces fork+exec on macOS at host spawn sites").
    #[cfg(unix)]
    #[tokio::test]
    async fn helper_spawn_uses_posix_spawn_without_forking() {
        let before_control = forks_on_this_thread();
        let mut control = std::process::Command::new("/bin/sh");
        control.args(["-c", "exit 0"]);
        // SAFETY: the hook does nothing; it only makes std take its fork path.
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut control, || Ok(()));
        }
        assert!(control.status().unwrap().success());
        assert_eq!(
            forks_on_this_thread(),
            before_control + 1,
            "the detector counts a pre_exec spawn on this thread"
        );

        let backend = waiting_helper();
        let before = forks_on_this_thread();
        running_helper_nice(&backend).await;
        assert_eq!(forks_on_this_thread(), before, "helper spawn forked");
    }

    /// The helper runs 10 nice levels below the thread that spawned it, capped at 19, in its own
    /// process group, and stops when its stdin closes.
    #[cfg(unix)]
    #[tokio::test]
    async fn helper_runs_ten_nice_levels_below_its_spawner() {
        let spawner = own_nice();
        let backend = waiting_helper();
        assert_eq!(running_helper_nice(&backend).await, (spawner + 10).min(19));
    }

    /// Linux keeps a nice value per thread: a spawning thread that is already niced passes its
    /// own value on, and the helper goes 10 below that.
    #[cfg(target_os = "linux")]
    #[test]
    fn helper_respects_an_already_niced_spawning_thread() {
        let process = own_nice();
        let (spawner, helper) = std::thread::spawn(|| {
            let target = (own_nice() + 3).min(19);
            // SAFETY: on Linux PRIO_PROCESS with 0 changes only this short-lived test thread.
            assert_eq!(
                unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, target) },
                0
            );
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let backend = waiting_helper();
            let helper = runtime.block_on(running_helper_nice(&backend));
            (own_nice(), helper)
        })
        .join()
        .unwrap();
        assert_eq!(spawner, (process + 3).min(19));
        assert_eq!(helper, (spawner + 10).min(19));
    }

    /// A helper that exits before the host lowers it is not refused: its exit is left to
    /// `child_task`, as with the old pre-exec hook. (On macOS an exited, unreaped leader no longer
    /// answers setpriority.)
    #[cfg(unix)]
    #[tokio::test]
    async fn lowering_an_already_exited_helper_is_not_an_error() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while !child_exited_unreaped(pid).unwrap() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("helper exit deadline");
        assert!(lower_helper_priority(pid).is_ok());
        assert!(child.wait().await.unwrap().success());
    }

    #[test]
    fn allowed_env_vars_include_required_windows_keys() {
        for key in [
            "SYSTEMROOT",
            "WINDIR",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "HOMEDRIVE",
            "HOMEPATH",
            "PROGRAMDATA",
            "SYSTEMDRIVE",
            "COMSPEC",
            "PATHEXT",
        ] {
            assert!(
                ALLOWED_ENV_VARS.contains(&key),
                "missing Windows env key {key} in ALLOWED_ENV_VARS"
            );
        }
    }
}
