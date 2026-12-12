//! On-demand pull request reads with visibility leases and credential-scoped caching.
//!
//! Detail TTL/capacity and shared flights are adapted from GOAT v1 @ 25cd07b7ba5:
//! `apps/server/src/pullRequest/PullRequestService.ts:158-177` and
//! `apps/server/src/git/prLookupFlights.ts:12-41`.

use std::{
    collections::HashMap,
    error::Error,
    num::NonZeroU32,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use futures_util::future::{AbortHandle, Abortable, BoxFuture, FutureExt, Shared};
use goat2_contracts::{PullRequestState, PullRequestSummary};
use tokio::sync::watch;

pub mod azure_credentials;
pub mod checkout_info;
pub mod child_env;
pub mod cli_credentials;
pub mod credentials;
pub mod git_actions;
pub mod gitea_credentials;
pub mod github_app;
pub mod host;
pub mod merge_proof;
pub mod native;
pub mod pr_read_decode;
pub mod pr_watch;
pub mod protocol;
pub mod quota;
mod read_flight;
pub mod spend;
pub mod vcs_broadcaster;
mod vcs_broadcaster_loops;
mod vcs_noisy_policy;
mod vcs_watcher;

use protocol::{ForgeProviderStatus, PullRequestActivity, PullRequestDetail};

use crate::secrets::SecretValue;
use credentials::{CredentialId, CredentialIdentity, CredentialSnapshot, CredentialSource};

const DETAIL_TTL: Duration = Duration::from_secs(60);
const MERGED_DETAIL_TTL: Duration = Duration::from_secs(10 * 60);
/// Repeated cross-repository searches within this window reuse the credential-scoped answer.
const SEARCH_TTL: Duration = Duration::from_secs(30);
const CACHE_CAPACITY: usize = 128;
const MAX_FLIGHTS: usize = 64;
const MAX_WAITERS: usize = 64;
static NEXT_SURFACE_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PullRequestRef {
    pub cwd: PathBuf,
    pub host: String,
    pub repository: String,
    pub number: NonZeroU32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepositoryRef {
    pub cwd: PathBuf,
    pub host: String,
    pub repository: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepositoryParent {
    pub repository: String,
    pub parent: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PullRequestListRef {
    pub cwd: PathBuf,
    pub host: String,
    pub repository: String,
    pub query: Option<String>,
    pub author: Option<String>,
    pub draft: Option<bool>,
    pub review: Option<String>,
    pub checks: Option<String>,
    pub labels: Option<Vec<String>>,
    pub state: goat2_contracts::PullRequestListState,
    pub involvement: goat2_contracts::PullRequestInvolvement,
    pub limit: u8,
    pub cursor: Option<goat2_contracts::PullRequestListCursor>,
}

/// A bounded cross-repository search (docs/design/forge-cross-repo-search.md).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PullRequestSearchRef {
    pub cwd: PathBuf,
    pub host: String,
    pub relation: goat2_contracts::PullRequestSearchRelation,
    pub state: goat2_contracts::PullRequestListState,
    pub repositories: Option<Vec<String>>,
    pub organizations: Option<Vec<String>>,
    pub query: Option<String>,
    pub limit: u8,
    pub cursor: Option<goat2_contracts::PullRequestSearchCursor>,
}

/// All parameters that affect a PR read belong to its flight and cache key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PrReadParams {
    Issue,
    CheckoutInfo,
    Timeline,
    ViewedFiles,
    CheckLog {
        check_url: String,
    },
    WorkflowRuns {
        run_id: Option<u64>,
        include_workflows: bool,
    },
    Deployments,
    Diff {
        cursor: Option<String>,
        commit: Option<String>,
        path: Option<String>,
        revision: Option<(String, String)>,
    },
    Contents {
        commit: Option<String>,
        change_type: String,
        old_path: String,
        new_path: String,
    },
    IssueComments {
        page: u16,
    },
    IssueSearch {
        input: goat2_contracts::IssueSearchInput,
    },
}
impl PrReadParams {
    fn operation(&self) -> ForgeOperation {
        match self {
            Self::Issue => ForgeOperation::IssueGet,
            Self::IssueComments { .. } => ForgeOperation::IssueComments,
            Self::IssueSearch { .. } => ForgeOperation::IssueSearch,
            Self::CheckoutInfo => ForgeOperation::PullRequestCheckoutInfo,
            Self::Timeline => ForgeOperation::PullRequestTimeline,
            Self::ViewedFiles => ForgeOperation::PullRequestViewedFiles,
            Self::CheckLog { .. } => ForgeOperation::PullRequestCheckLog,
            Self::WorkflowRuns { .. } => ForgeOperation::PullRequestWorkflowRuns,
            Self::Deployments => ForgeOperation::PullRequestDeployments,
            Self::Diff { .. } => ForgeOperation::PullRequestDiff,
            Self::Contents { .. } => ForgeOperation::PullRequestDiffFileContents,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum RequestKey {
    Single(PullRequestRef),
    Repository(RepositoryRef),
    List(PullRequestListRef),
    PrRead(PullRequestRef, PrReadParams),
    Search(PullRequestSearchRef),
}

impl RequestKey {
    fn host(&self) -> &str {
        match self {
            Self::Single(r) => &r.host,
            Self::Repository(r) => &r.host,
            Self::List(r) => &r.host,
            Self::PrRead(r, _) => &r.host,
            Self::Search(r) => &r.host,
        }
    }
}

pub type ForgeBackendError = Box<dyn Error + Send + Sync + 'static>;

/// Compatibility backend for the credential-free WP1 fake helper only. Real adapters must use
/// `ScopedForgeBackend`, which is passed the admitted snapshot at dispatch.
#[async_trait]
pub trait ForgeBackend: Send + Sync + 'static {
    async fn read_repository_parent(
        &self,
        _request: &RepositoryRef,
    ) -> Result<RepositoryParent, ForgeBackendError> {
        Err(Box::new(ForgeError::Unavailable))
    }
    async fn read_pr(
        &self,
        _request: &PullRequestRef,
        _params: &PrReadParams,
    ) -> Result<ForgeRead, ForgeBackendError> {
        Err(Box::new(ForgeError::Unavailable))
    }
    async fn read_pull_request(
        &self,
        request: &PullRequestRef,
    ) -> Result<PullRequestSummary, ForgeBackendError>;
    async fn read_detail(
        &self,
        _request: &PullRequestRef,
    ) -> Result<PullRequestDetail, ForgeBackendError> {
        Err(Box::new(ForgeError::Unavailable))
    }
    async fn read_providers(
        &self,
        _request: &PullRequestRef,
    ) -> Result<Vec<ForgeProviderStatus>, ForgeBackendError> {
        Err(Box::new(ForgeError::Unavailable))
    }
    async fn read_activity(
        &self,
        _request: &PullRequestRef,
    ) -> Result<PullRequestActivity, ForgeBackendError> {
        Err(Box::new(ForgeError::Unavailable))
    }
}

/// A real adapter builds the credential-bearing frame synchronously while the snapshot is
/// current. Queued transports must evaluate the supplied fence at the write boundary, before
/// any bytes leave the process. Rotation after that write is an in-flight request; the service
/// fences its completion. Never reread ambient credentials or substitute another account.
pub trait ScopedForgeBackend: Send + Sync + 'static {
    /// Each credential's quota and pauses as the backend last saw them (host diagnostics).
    fn quota_report(&self) -> Vec<quota::QuotaReport> {
        Vec::new()
    }
    fn dispatch_repository_parent(
        &self,
        _request: &RepositoryRef,
        _context: &ExecutionContext,
        _identity: &CredentialIdentity,
        _value: Option<&SecretValue>,
        _fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        Err(Box::new(ForgeError::Unavailable))
    }
    /// Prepare a single PR operation under the admitted credential; mutations are never retried.
    fn dispatch_pr_write(
        &self,
        _request: &PullRequestRef,
        _method: &str,
        _input: &serde_json::Value,
        _identity: &CredentialIdentity,
        _value: Option<&SecretValue>,
        _fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<serde_json::Value, ForgeBackendError>>, ForgeBackendError>
    {
        Err(Box::new(ForgeError::Unavailable))
    }
    /// `quota.spend` (RL-C1): the admitted credential's GitHub spend as the running helper counted
    /// it. Never starts a helper; an older helper answers it as an unknown method.
    fn dispatch_quota_spend(
        &self,
        _identity: &CredentialIdentity,
        _value: Option<&SecretValue>,
        _fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<serde_json::Value, ForgeBackendError>>, ForgeBackendError>
    {
        Err(Box::new(ForgeError::Unavailable))
    }
    /// Incremental repository activity feed (`repo.activity_feed`) under the admitted credential
    /// with background quota priority (`allow_reserve: false`).
    fn dispatch_repo_activity_feed(
        &self,
        _request: &RepositoryRef,
        _input: &serde_json::Value,
        _identity: &CredentialIdentity,
        _value: Option<&SecretValue>,
        _fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<serde_json::Value, ForgeBackendError>>, ForgeBackendError>
    {
        Err(Box::new(ForgeError::Unavailable))
    }
    fn dispatch_pr_read(
        &self,
        _request: &PullRequestRef,
        _params: &PrReadParams,
        _context: &ExecutionContext,
        _identity: &CredentialIdentity,
        _value: Option<&SecretValue>,
        _fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        Err(Box::new(ForgeError::Unavailable))
    }
    fn dispatch_list(
        &self,
        _request: &PullRequestListRef,
        _context: &ExecutionContext,
        _identity: &CredentialIdentity,
        _value: Option<&SecretValue>,
        _fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        Err(Box::new(ForgeError::Unavailable))
    }
    fn dispatch_search(
        &self,
        _request: &PullRequestSearchRef,
        _context: &ExecutionContext,
        _identity: &CredentialIdentity,
        _value: Option<&SecretValue>,
        _fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        Err(Box::new(ForgeError::Unavailable))
    }
    /// Compatibility seam for adapters that initiate summary dispatch synchronously.
    fn dispatch(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>;

    /// Prepare one admitted operation. Queued transports must honor `fence` on first write.
    fn dispatch_operation(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        _fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        if context.operation != ForgeOperation::PullRequestSummary {
            return Err(Box::new(ForgeError::Unavailable));
        }
        let read = self.dispatch(
            request,
            context,
            identity,
            value.ok_or(ForgeError::Unavailable)?,
        )?;
        Ok(async move { read.await.map(ForgeRead::Summary) }.boxed())
    }
}

/// A credential and lease generation check for the transport's first actual write.
#[derive(Clone)]
pub struct DispatchFence {
    snapshot: CredentialSnapshot,
    state: Arc<Mutex<State>>,
    invalidated: Arc<AtomicBool>,
}
impl DispatchFence {
    /// Execute a synchronous first-write attempt while this snapshot remains current. A writer
    /// whose attempt is pending must call this again before its next attempt. The callback must
    /// not await or re-enter the credential store or ForgeService.
    pub fn run<T>(&self, action: impl FnOnce() -> T) -> Result<T, ForgeError> {
        self.snapshot
            .if_current(&self.state, || {
                if self.invalidated.load(Ordering::SeqCst) {
                    Err(ForgeError::Invalidated)
                } else {
                    Ok(action())
                }
            })
            .map_err(map_credential_error)?
    }
}

#[derive(Clone, Debug, serde::Serialize)]
#[serde(untagged)]
pub enum ForgeRead {
    Issue(Box<goat2_contracts::IssueDetail>),
    RepositoryParent(RepositoryParent),
    CheckoutInfo(checkout_info::CheckoutInfo),
    Summary(PullRequestSummary),
    Detail(PullRequestDetail),
    Activity(PullRequestActivity),
    Providers(Vec<ForgeProviderStatus>),
    List(goat2_contracts::PullRequestListResult),
    Timeline(goat2_contracts::PullRequestActivity),
    ViewedFiles(goat2_contracts::PullRequestViewedFiles),
    CheckLog(goat2_contracts::PullRequestCheckLog),
    WorkflowRuns(goat2_contracts::PullRequestWorkflowRuns),
    Deployments(Box<goat2_contracts::PullRequestDeployments>),
    Search(Box<goat2_contracts::PullRequestSearchResult>),
    Diff(goat2_contracts::PullRequestDiffResult),
    DiffFileContents(goat2_contracts::PullRequestDiffFileContentsResult),
    DetailWithAssignees(Box<protocol::PullRequestDetailEnvelope>),
    IssueComments(Box<goat2_contracts::IssueCommentPage>),
    IssueSearch(Box<goat2_contracts::IssueSearchPage>),
}

impl ForgeRead {
    fn into_contract_detail(self) -> Result<goat2_contracts::PullRequestDetail, ForgeError> {
        match self {
            Self::Detail(detail) => Ok(detail.into()),
            Self::DetailWithAssignees(detail) => Ok((*detail).into()),
            _ => Err(ForgeError::Transport),
        }
    }
}

/// Machine/host execution identity selected by the caller; it must distinguish execution contexts
/// whose paths or credentials can differ. The operation is part of the cache and flight key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ExecutionContext {
    pub execution: String,
    pub operation: ForgeOperation,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ForgeOperation {
    IssueGet,
    RepositoryParent,
    PullRequestCheckoutInfo,
    PullRequestSummary,
    PullRequestDetail,
    PullRequestActivity,
    PullRequestTimeline,
    PullRequestViewedFiles,
    PullRequestCheckLog,
    PullRequestWorkflowRuns,
    PullRequestDeployments,
    PullRequestDiff,
    PullRequestDiffFileContents,
    ProviderStatus,
    PullRequestList,
    PullRequestSearch,
    IssueComments,
    IssueSearch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceId(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ForgeError {
    #[error("pull request surface is closed")]
    SurfaceClosed,
    #[error("pull request read invalidated")]
    Invalidated,
    #[error("forge driver unavailable")]
    Unavailable,
    #[error("forge authentication required")]
    Unauthenticated,
    #[error("forge access forbidden")]
    Forbidden,
    #[error("pull request write precondition failed")]
    WritePrecondition,
    #[error("invalid forge request")]
    BadRequest,
    #[error("no repository origin found")]
    NoRepository,
    #[error("pull request not found")]
    NotFound,
    #[error("pull request read cancelled")]
    Cancelled,
    #[error("pull request read timed out")]
    Timeout,
    #[error("This GitLab list is too large to load at once; narrow it with filters")]
    PayloadTooLarge,
    #[error("Cursor Origin pull request lists are unavailable until the account can be verified.")]
    OriginViewerUnavailable,
    #[error("This forge does not publish a supported pull request head ref for checkout.")]
    CheckoutUnsupported,
    #[error("forge transport failed")]
    Transport,
    #[error("rerun batch outcome is unknown")]
    PartialRerunUnknown { accepted_runs: u8 },
    #[error("forge is busy")]
    Busy,
    #[error("forge rate limit reached")]
    RateLimited { retry_at: Option<u64> },
    #[error("pull request read failed")]
    BackendFailed,
}

type ReadResult = Result<ForgeRead, ForgeError>;
type SharedRead = Shared<BoxFuture<'static, ReadResult>>;
trait Clock: Send + Sync {
    fn now(&self) -> Instant;
}
struct SystemClock;
impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ReadScope {
    Fake(ForgeOperation),
    Credential {
        context: ExecutionContext,
        identity: CredentialIdentity,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ReadKey {
    request: RequestKey,
    scope: ReadScope,
}
impl ReadKey {
    fn credential_id(&self) -> Option<&CredentialId> {
        match &self.scope {
            ReadScope::Credential { identity, .. } => identity.configured().map(|(id, _)| id),
            ReadScope::Fake(_) => None,
        }
    }
}
struct CacheEntry {
    value: ForgeRead,
    stored_at: Instant,
    expires_at: Instant,
}
struct Flight {
    identity: Arc<()>,
    future: SharedRead,
    abort: AbortHandle,
    waiters: usize,
    waiters_by_surface: HashMap<SurfaceId, usize>,
}
struct Generation {
    invalidated: Arc<AtomicBool>,
    waiters: usize,
}
struct AdmittedValue {
    value: SecretValue,
    waiters: usize,
}
#[derive(Clone)]
enum SurfaceScope {
    Fake,
    Credential {
        context: ExecutionContext,
        source: Arc<dyn CredentialSource>,
    },
}
struct Surface {
    request: RequestKey,
    scope: SurfaceScope,
    closed: watch::Sender<bool>,
}
#[derive(Default)]
struct State {
    surfaces: HashMap<SurfaceId, Surface>,
    cache: HashMap<ReadKey, CacheEntry>,
    flights: HashMap<ReadKey, Flight>,
    generations: HashMap<ReadKey, Generation>,
    admitted_values: HashMap<CredentialIdentity, AdmittedValue>,
    fresh_flights: usize,
}
#[derive(Clone)]
enum Backend {
    Fake(Arc<dyn ForgeBackend>),
    Scoped(Arc<dyn ScopedForgeBackend>),
}

/// In-memory reader. Clones share leases, 60-second (10-minute merged) cache and flights.
#[derive(Clone)]
pub struct ForgeService {
    backend: Backend,
    state: Arc<Mutex<State>>,
    clock: Arc<dyn Clock>,
}
impl ForgeService {
    /// WP1 compatibility: a credential-free fake-only scope. Never use for a real provider.
    pub fn new(backend: Arc<dyn ForgeBackend>) -> Self {
        Self::construct(Backend::Fake(backend))
    }
    /// Real adapters must use this constructor and `open_scoped_surface`.
    pub fn with_credentials(backend: Arc<dyn ScopedForgeBackend>) -> Self {
        Self::construct(Backend::Scoped(backend))
    }
    /// True when backed by a credential-scoped production backend (`open_scoped_surface` /
    /// `read_fresh_scoped`). False for credential-free fake test backends.
    pub fn is_scoped(&self) -> bool {
        matches!(self.backend, Backend::Scoped(_))
    }
    /// Each credential's quota and pauses as the backend last saw them (host diagnostics).
    pub fn quota_report(&self) -> Vec<quota::QuotaReport> {
        match &self.backend {
            Backend::Scoped(backend) => backend.quota_report(),
            _ => Vec::new(),
        }
    }
    fn construct(backend: Backend) -> Self {
        Self {
            backend,
            state: Arc::new(Mutex::new(State::default())),
            clock: Arc::new(SystemClock),
        }
    }
    /// Open a credential-free WP1 fake surface. No I/O is started here.
    pub fn open_surface(&self, request: PullRequestRef) -> SurfaceId {
        assert!(
            matches!(self.backend, Backend::Fake(_)),
            "fake surfaces require a fake backend"
        );
        self.open(RequestKey::Single(request), SurfaceScope::Fake)
    }
    /// Open a credential-scoped surface. The source is read only after the lease is admitted.
    pub fn open_scoped_surface(
        &self,
        request: PullRequestRef,
        context: ExecutionContext,
        source: Arc<dyn CredentialSource>,
    ) -> Result<SurfaceId, ForgeError> {
        if !matches!(self.backend, Backend::Scoped(_))
            || context.execution.trim().is_empty()
            || context.execution != context.execution.trim()
            || context.execution.chars().any(char::is_control)
            || !valid_repository(&request.repository)
        {
            return Err(ForgeError::Unavailable);
        }
        Ok(self.open(
            RequestKey::Single(request),
            SurfaceScope::Credential { context, source },
        ))
    }
    fn open(&self, request: RequestKey, scope: SurfaceScope) -> SurfaceId {
        let id = SurfaceId(
            NEXT_SURFACE_ID
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                .expect("surface ID space exhausted"),
        );
        let (closed, _) = watch::channel(false);
        self.state
            .lock()
            .expect("forge state poisoned")
            .surfaces
            .insert(
                id,
                Surface {
                    request,
                    scope,
                    closed,
                },
            );
        id
    }
    /// Closing a lease cancels only its waiters; a shared call survives while another lease waits.
    pub fn close_surface(&self, id: SurfaceId) -> bool {
        let cancelled = {
            let mut state = self.state.lock().expect("forge state poisoned");
            let Some(surface) = state.surfaces.remove(&id) else {
                return false;
            };
            surface.closed.send_replace(true);
            let mut empty = Vec::new();
            for (key, flight) in &mut state.flights {
                flight.waiters -= flight.waiters_by_surface.remove(&id).unwrap_or(0);
                if flight.waiters == 0 {
                    empty.push(key.clone());
                }
            }
            empty
                .into_iter()
                .filter_map(|key| state.flights.remove(&key))
                .collect::<Vec<_>>()
        };
        for flight in cancelled {
            flight.abort.abort();
        }
        true
    }
    /// Invalidates every credential scope for this exact PR and prevents stale completions.
    pub fn invalidate(&self, request: &PullRequestRef) {
        invalidate_matching(
            &self.state,
            |key| matches!(&key.request, RequestKey::Single(r) | RequestKey::PrRead(r, _) if r == request),
        );
    }

    /// Acquire identity only after lease admission and before consulting cache or flights.
    pub async fn read(&self, id: SurfaceId) -> Result<PullRequestSummary, ForgeError> {
        match self
            .read_operation(id, ForgeOperation::PullRequestSummary, false)
            .await?
        {
            ForgeRead::Summary(value) => Ok(value),
            _ => Err(ForgeError::Transport),
        }
    }
    pub async fn read_detail(&self, id: SurfaceId) -> Result<PullRequestDetail, ForgeError> {
        match self
            .read_operation(id, ForgeOperation::PullRequestDetail, false)
            .await?
        {
            ForgeRead::Detail(value) => Ok(value),
            ForgeRead::DetailWithAssignees(value) => Ok(value.detail),
            _ => Err(ForgeError::Transport),
        }
    }
    async fn read_contract_detail(
        &self,
        id: SurfaceId,
    ) -> Result<goat2_contracts::PullRequestDetail, ForgeError> {
        self.read_operation(id, ForgeOperation::PullRequestDetail, false)
            .await?
            .into_contract_detail()
    }
    pub async fn read_providers(
        &self,
        id: SurfaceId,
    ) -> Result<Vec<ForgeProviderStatus>, ForgeError> {
        match self
            .read_operation(id, ForgeOperation::ProviderStatus, false)
            .await?
        {
            ForgeRead::Providers(value) => Ok(value),
            _ => Err(ForgeError::Transport),
        }
    }
    /// Perform one independent read and close its lease even if the future is dropped.
    pub async fn read_fresh(
        &self,
        request: PullRequestRef,
        operation: ForgeOperation,
    ) -> ReadResult {
        if !matches!(self.backend, Backend::Fake(_)) {
            return Err(ForgeError::Unavailable);
        }
        let lease = self.open_fresh(RequestKey::Single(request), SurfaceScope::Fake)?;
        let id = lease.id;
        self.read_operation(id, operation, true).await
    }
    /// Credential-scoped counterpart to `read_fresh`.
    pub async fn read_fresh_scoped(
        &self,
        request: PullRequestRef,
        context: ExecutionContext,
        source: Arc<dyn CredentialSource>,
    ) -> ReadResult {
        let operation = context.operation;
        if !matches!(self.backend, Backend::Scoped(_))
            || context.execution.trim().is_empty()
            || context.execution != context.execution.trim()
            || context.execution.chars().any(char::is_control)
            || !valid_repository(&request.repository)
        {
            return Err(ForgeError::Unavailable);
        }
        let lease = self.open_fresh(
            RequestKey::Single(request),
            SurfaceScope::Credential { context, source },
        )?;
        let id = lease.id;
        self.read_operation(id, operation, true).await
    }
    pub async fn read_repository_parent_fake(&self, request: RepositoryRef) -> ReadResult {
        if !matches!(self.backend, Backend::Fake(_)) || !valid_repository(&request.repository) {
            return Err(ForgeError::Unavailable);
        }
        let lease = self.open_fresh(RequestKey::Repository(request), SurfaceScope::Fake)?;
        self.read_operation(lease.id, ForgeOperation::RepositoryParent, true)
            .await
    }
    pub async fn read_repository_parent_scoped(
        &self,
        request: RepositoryRef,
        context: ExecutionContext,
        source: Arc<dyn CredentialSource>,
    ) -> ReadResult {
        if !self.is_scoped()
            || context.operation != ForgeOperation::RepositoryParent
            || context.execution.trim().is_empty()
            || context.execution != context.execution.trim()
            || context.execution.chars().any(char::is_control)
            || !valid_repository(&request.repository)
        {
            return Err(ForgeError::Unavailable);
        }
        let lease = self.open_fresh(
            RequestKey::Repository(request),
            SurfaceScope::Credential { context, source },
        )?;
        self.read_operation(lease.id, ForgeOperation::RepositoryParent, true)
            .await
    }
    pub async fn read_list_scoped(
        &self,
        request: PullRequestListRef,
        context: ExecutionContext,
        source: Arc<dyn CredentialSource>,
    ) -> ReadResult {
        if !self.is_scoped()
            || context.operation != ForgeOperation::PullRequestList
            || context.execution.trim().is_empty()
            || !valid_repository(&request.repository)
        {
            return Err(ForgeError::Unavailable);
        }
        let lease = self.open_fresh(
            RequestKey::List(request),
            SurfaceScope::Credential { context, source },
        )?;
        self.read_operation(lease.id, ForgeOperation::PullRequestList, true)
            .await
    }
    /// Non-fresh searches share one flight and a short credential-scoped cache entry.
    pub async fn read_search_scoped(
        &self,
        request: PullRequestSearchRef,
        context: ExecutionContext,
        source: Arc<dyn CredentialSource>,
        fresh: bool,
    ) -> ReadResult {
        if !self.is_scoped()
            || context.operation != ForgeOperation::PullRequestSearch
            || context.execution.trim().is_empty()
            || context.execution != context.execution.trim()
            || context.execution.chars().any(char::is_control)
            || request.host.is_empty()
        {
            return Err(ForgeError::Unavailable);
        }
        let lease = self.open_fresh(
            RequestKey::Search(request),
            SurfaceScope::Credential { context, source },
        )?;
        self.read_operation(lease.id, ForgeOperation::PullRequestSearch, fresh)
            .await
    }
    pub async fn read_pr_fake(&self, request: PullRequestRef, params: PrReadParams) -> ReadResult {
        if !matches!(self.backend, Backend::Fake(_)) {
            return Err(ForgeError::Unavailable);
        }
        let operation = params.operation();
        let fresh = matches!(params, PrReadParams::ViewedFiles);
        let lease = self.open_fresh(RequestKey::PrRead(request, params), SurfaceScope::Fake)?;
        self.read_operation(lease.id, operation, fresh).await
    }
    pub async fn read_pr_scoped(
        &self,
        request: PullRequestRef,
        params: PrReadParams,
        context: ExecutionContext,
        source: Arc<dyn CredentialSource>,
    ) -> ReadResult {
        if !self.is_scoped()
            || context.operation != params.operation()
            || context.execution.trim().is_empty()
            || context.execution != context.execution.trim()
            || context.execution.chars().any(char::is_control)
            || !valid_repository(&request.repository)
        {
            return Err(ForgeError::Unavailable);
        }
        let operation = params.operation();
        let fresh = matches!(params, PrReadParams::ViewedFiles);
        let lease = self.open_fresh(
            RequestKey::PrRead(request, params),
            SurfaceScope::Credential { context, source },
        )?;
        self.read_operation(lease.id, operation, fresh).await
    }
    fn open_fresh(
        &self,
        request: RequestKey,
        scope: SurfaceScope,
    ) -> Result<FreshLease, ForgeError> {
        let admission = {
            let mut state = self.state.lock().expect("forge state poisoned");
            if state.fresh_flights >= MAX_FLIGHTS {
                return Err(ForgeError::Busy);
            }
            state.fresh_flights += 1;
            // Owns the reservation from here: a panic in open() still releases it.
            FreshAdmission {
                state: self.state.clone(),
            }
        };
        let id = self.open(request, scope);
        Ok(FreshLease {
            service: self.clone(),
            id,
            _admission: admission,
        })
    }
}

fn map_backend_error(error: ForgeBackendError) -> ForgeError {
    error
        .downcast_ref::<ForgeError>()
        .copied()
        .unwrap_or(ForgeError::BackendFailed)
}
fn map_credential_error(error: credentials::CredentialError) -> ForgeError {
    match error {
        credentials::CredentialError::Changed => ForgeError::Invalidated,
        _ => ForgeError::Unavailable,
    }
}
fn valid_repository(repository: &str) -> bool {
    repository.len() <= 2048
        && !repository.chars().any(char::is_control)
        && repository.split('/').count() >= 2
        && repository
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != ".." && part == part.trim())
}
fn request_matches_origin(host: &str, origin: &str) -> bool {
    if host.contains(['/', '@', '?', '#', '\\']) || host.trim() != host {
        return false;
    }
    let Ok(origin_url) = url::Url::parse(origin) else {
        return false;
    };
    let Ok(authority) = url::Url::parse(&format!("{}://{}/", origin_url.scheme(), host)) else {
        return false;
    };
    authority.origin().ascii_serialization() == origin
        && authority.username().is_empty()
        && authority.password().is_none()
}
fn contains_value<T: serde::Serialize>(summary: &T, value: &SecretValue) -> bool {
    fn walk(value: &serde_json::Value, secret: &str) -> bool {
        match value {
            serde_json::Value::String(s) => s.contains(secret),
            serde_json::Value::Array(items) => items.iter().any(|v| walk(v, secret)),
            serde_json::Value::Object(items) => items.values().any(|v| walk(v, secret)),
            _ => false,
        }
    }
    serde_json::to_value(summary).map_or(true, |result| walk(&result, value.expose()))
}
fn invalidate_matching(state: &Arc<Mutex<State>>, matches: impl Fn(&ReadKey) -> bool) {
    let mut state = state.lock().expect("forge state poisoned");
    invalidate_locked(&mut state, matches);
}
fn invalidate_locked(state: &mut State, matches: impl Fn(&ReadKey) -> bool) {
    state.cache.retain(|key, _| !matches(key));
    state.generations.retain(|key, generation| {
        if matches(key) {
            generation.invalidated.store(true, Ordering::SeqCst);
            false
        } else {
            true
        }
    });
    let keys: Vec<_> = state
        .flights
        .keys()
        .filter(|key| matches(key))
        .cloned()
        .collect();
    for key in keys {
        if let Some(flight) = state.flights.remove(&key) {
            flight.abort.abort();
        }
    }
}
fn invalidate_credential_state(state: &Arc<Mutex<State>>, id: &CredentialId) {
    invalidate_matching(state, |key| key.credential_id() == Some(id));
}

struct FreshLease {
    service: ForgeService,
    id: SurfaceId,
    _admission: FreshAdmission,
}
impl Drop for FreshLease {
    fn drop(&mut self) {
        self.service.close_surface(self.id);
    }
}

/// One reserved fresh-read slot, released when dropped (after the lease closes its surface).
struct FreshAdmission {
    state: Arc<Mutex<State>>,
}
impl Drop for FreshAdmission {
    fn drop(&mut self) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.fresh_flights = state.fresh_flights.saturating_sub(1);
    }
}

#[cfg(test)]
mod linked_refresh_tests;
#[cfg(test)]
mod spend_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tombstone_tests;

/// The user's home for test scratch folders (`~/.cache/goat2/scratch`): `HOME`, then
/// `USERPROFILE` (Windows usually has no `HOME`), the order the host uses
/// (`goat2_host_worktree::worktree::home_path::expand_home_path`).
#[cfg(test)]
pub(crate) fn test_home() -> std::path::PathBuf {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|home| !home.is_empty()))
        .map(std::path::PathBuf::from)
        .expect("HOME or USERPROFILE is set")
}
